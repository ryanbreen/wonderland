//! The changes that wait until every file of a Git patch has been read, and the backups.
//!
//! No file is touched before all of the results are there. Each new text and each backup is
//! first written under its own name, in a folder of ours beside its place. So it is the
//! file system that says whether it can hold a name, and whether two names are one.
use crate::files::{Files, Id, id, id_of, is_numbered, numbered, unlisted};
use crate::headers::{Kind, Unusable, relative};
use crate::write::{Look, contents, own_name, stage, text_of};
use crate::{GARBAGE, invalid};
use bu_opt::Parsed;
use std::{
    collections::{HashMap, HashSet},
    ffi::OsStr,
    fs, io,
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, MetadataExt, PermissionsExt},
    },
    path::{Path, PathBuf},
};

/// The file that a name holds, if the file has no other name. Two names for it are then one entry in a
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
/// The directories above `path`, the nearest first.
fn above(path: &Path) -> impl Iterator<Item = &Path> {
    let dirs = path.ancestors().skip(1);
    dirs.take_while(|dir| !dir.as_os_str().is_empty())
}
/// The directory that holds `path` now.
fn holder(path: &Path) -> Option<Id> {
    fs::metadata(folder(path)).ok().as_ref().map(id_of)
}
fn one_place(path: &Path) -> io::Error {
    invalid(format!("Two results have one place: {}", path.display()))
}

/// Say where the old text of a file is, when it cannot go back or go away.
fn left(file: &Path, old: &Path) {
    let (old, file) = (old.display(), file.display());
    bu_sys::eprintln!("patch: The text for {old} is in {file}");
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
}
enum Step {
    /// A directory is new: one for a new file, or one of the folders.
    Made(PathBuf),
    /// An empty directory has gone, which had these permissions.
    Unmade(PathBuf, fs::Permissions),
    /// An old file has left its place, in the directory `from`.
    Aside {
        file: PathBuf,
        old: PathBuf,
        from: Option<Id>,
    },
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
            self.done.push(Step::Made(dir.to_owned()));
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
                self.done.push(Step::Made(folder.clone()));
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
    /// Move the file at `old` out of the way, to a place beside `near`.
    fn put_aside(&mut self, old: &Path, near: &Path) -> io::Result<()> {
        // It can have left already, with its directory, or for a new one.
        if old.symlink_metadata().map_or(true, |meta| meta.is_dir()) {
            return Ok(());
        }
        let file = self.spare(near)?;
        let from = holder(old);
        match fs::rename(old, &file) {
            Ok(()) => self.done.push(Step::Aside {
                file,
                old: old.to_owned(),
                from,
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
            self.put_aside(target, target)?;
        }
        fs::rename(file, target)?;
        self.done.push(Step::Placed(target.to_owned()));
        Ok(())
    }
    /// Move the files that go out of the way of `target`: one that has the name of a directory
    /// above it, or all that are in a directory with its own name.
    fn clear_way(&mut self, target: &Path, gone: &Gone) -> io::Result<()> {
        for above in target.ancestors().skip(1).collect::<Vec<_>>() {
            if gone.has(above, true)? {
                self.put_aside(above, above)?;
            }
        }
        if !target.symlink_metadata().is_ok_and(|m| m.is_dir()) {
            return Ok(());
        }
        // The directory can have another spelling in the names that go.
        let there = id(target);
        for old in gone.0.values().flatten() {
            let above: Vec<_> = old.ancestors().skip(1).collect();
            let Some(depth) = above.iter().position(|dir| id(dir) == there) else {
                continue;
            };
            self.put_aside(old, target)?;
            for dir in &above[..=depth] {
                let Ok(meta) = dir.symlink_metadata() else {
                    break;
                };
                if fs::remove_dir(dir).is_err() {
                    break;
                }
                let step = Step::Unmade(dir.to_path_buf(), meta.permissions());
                self.done.push(step);
            }
        }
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
        let ready = self.ready.drain(..).map(|(file, _)| file);
        for file in ready.chain(self.held.drain(..)) {
            let _ = fs::remove_file(file);
        }
        self.folders.clear();
        while let Some(step) = self.done.pop() {
            match step {
                // A folder with an old file that could not go back stays.
                Step::Made(dir) => {
                    let _ = fs::remove_dir(dir);
                }
                Step::Unmade(dir, before) => {
                    let _ = fs::create_dir(&dir).and_then(|()| fs::set_permissions(dir, before));
                }
                Step::Aside { file, old, .. } | Step::Over { file, target: old } => {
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
    }
    /// Remove the old files, and return those that left their places.
    fn finish(&mut self) -> io::Result<Vec<Left>> {
        let mut gone = vec![];
        let mut result = Ok(());
        for step in std::mem::take(&mut self.done) {
            let (file, old) = match step {
                Step::Aside { file, old, from } => {
                    gone.push(Left {
                        path: old.clone(),
                        from,
                        told: false,
                    });
                    (file, old)
                }
                Step::Over { file, target } => (file, target),
                _ => continue,
            };
            if let Err(e) = fs::remove_file(&file) {
                left(&file, &old);
                result = result.and(Err(e));
            }
        }
        for file in self.held.drain(..) {
            let _ = fs::remove_file(file);
        }
        for (_, folder) in self.folders.drain() {
            let _ = fs::remove_dir(folder);
        }
        result.map(|()| gone)
    }
}

/// Keeps the old contents of files.
pub(crate) struct Keeper<'a> {
    options: &'a Parsed<'a>,
    plan: bu_copy::Backup,
    quoting: bu_quote::Style,
    pub files: Files,
    /// The files whose first text has been seen to.
    saved: HashMap<PathBuf, Saved>,
    waiting: Vec<Backup>,
    /// The links that the caller's -B leads through, each with the folder in the working
    /// directory that it led to at the start.
    chosen: HashMap<PathBuf, PathBuf>,
}
enum Saved {
    /// No backups are wanted.
    Not,
    /// It waits with this number.
    Waits(usize),
    At(PathBuf),
}
struct Backup {
    target: PathBuf,
    /// The first name to try.
    path: PathBuf,
    text: Vec<u8>,
    look: Look,
}
impl<'a> Keeper<'a> {
    pub fn new(options: &'a Parsed<'a>, plan: bu_copy::Backup, quoting: bu_quote::Style) -> Self {
        // Without the slash at its end, which would follow the link.
        let prefix = crate::session::value(options, "prefix");
        let prefix = prefix.map(|text| Path::new(text).components().as_path());
        let here = fs::canonicalize(".").ok();
        let links = prefix.into_iter().flat_map(Path::ancestors);
        let chosen = links.filter(|dir| dir.is_symlink()).filter_map(|link| {
            let to = fs::canonicalize(link).ok()?;
            to.starts_with(here.as_ref()?)
                .then(|| (link.to_owned(), to))
        });
        Self {
            chosen: chosen.collect(),
            options,
            plan,
            quoting,
            files: Files::default(),
            saved: HashMap::new(),
            waiting: vec![],
        }
    }
    /// Whether `path`, a place for a backup of `target`, leads through a symbolic link that
    /// this patch, or an earlier one, can have made. That is one in the working directory,
    /// unless the caller chose it.
    fn through_link(&self, path: &Path, target: &Path) -> io::Result<bool> {
        for link in path.ancestors().skip(1).filter(|dir| dir.is_symlink()) {
            let there = |to: &PathBuf| fs::canonicalize(link).is_ok_and(|now| now == *to);
            if self.chosen.get(link).is_some_and(there)
                || target.ancestors().skip(1).any(|dir| dir == link)
            {
                continue;
            }
            // One whose directory is not known counts as a link in this one.
            let here = fs::canonicalize(".")?;
            if fs::canonicalize(folder(link)).map_or(true, |dir| dir.starts_with(here)) {
                return Ok(true);
            }
        }
        Ok(false)
    }
    /// Where to keep the old contents of `target`.
    fn place(&self, target: &Path) -> io::Result<Option<PathBuf>> {
        let value = |key| crate::session::value(self.options, key);
        let (prefix, base, suffix) = (value("prefix"), value("basename-prefix"), value("suffix"));
        if prefix.or(base).or(suffix).is_none() {
            return match (self.plan.name(target), &self.plan) {
                (Err(e), bu_copy::Backup::Existing(suffix)) if unlisted(&e) => {
                    let mut name = name(target)?.to_owned();
                    name.push(suffix);
                    Ok(Some(target.with_file_name(name)))
                }
                (Err(e), _) if unlisted(&e) => Ok(numbered(target)?.next()),
                (place, _) => place,
            };
        }
        let mut name = base.map(OsStr::to_owned).unwrap_or_default();
        name.push(target.file_name().ok_or_else(|| invalid(GARBAGE))?);
        name.push(suffix.unwrap_or_default());
        let place = target.with_file_name(name);
        let mut path = prefix.map(OsStr::to_owned).unwrap_or_default();
        path.push(place);
        Ok(Some(path.into()))
    }
    /// Keep `text`, which `target` has if it `was` there. A second patch for the file finds the
    /// results of the first, so the first text stays. If that is about `another` file, which
    /// got the name since, both are kept. The result is false when nothing was kept now.
    pub fn keep(
        &mut self,
        target: &Path,
        text: &[u8],
        was: Option<Kind>,
        another: bool,
    ) -> io::Result<bool> {
        let mut path = self.place(target)?;
        // The backup of the file under another spelling of its name.
        let ours = path.as_ref().filter(|path| {
            let of = self.files.backup_of(path);
            of.is_some_and(|of| of == target || id(of).is_some_and(|of| Some(of) == id(target)))
        });
        let same = match (self.saved.get(target), ours) {
            (Some(Saved::Not), _) => Some(true),
            (Some(&Saved::Waits(n)), _) => Some(self.waiting[n].text == text),
            (Some(Saved::At(first)), _) | (None, Some(first)) => {
                Some(contents(first).is_ok_and(|kept| kept.0 == text))
            }
            (None, None) => None,
        };
        if let Some(same) = same {
            if !another || same {
                return Ok(false);
            }
            path = numbered(target)?.next();
        }
        let Some(path) = path else {
            self.saved.insert(target.to_owned(), Saved::Not);
            return Ok(true);
        };
        let look = was.map(|kind| Look::of(target, kind)).transpose()?;
        let look = look.unwrap_or_default();
        let (target, text) = (target.to_owned(), text.to_vec());
        let waits = Saved::Waits(self.waiting.len());
        self.saved.insert(target.clone(), waits);
        self.waiting.push(Backup {
            target,
            path,
            text,
            look,
        });
        Ok(true)
    }
}

/// What a patch makes of one file.
pub(crate) struct Change {
    pub target: PathBuf,
    pub what: What,
    /// The old name of a file that was renamed.
    pub old: Option<PathBuf>,
    /// What the target can have that this part of the patch did not read.
    pub over: Option<Kind>,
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
/// Names that go, by the files that have them.
#[derive(Default)]
struct Gone(HashMap<Id, Vec<PathBuf>>);
impl Gone {
    fn add(&mut self, path: &Path) {
        if let Some(id) = id(path) {
            self.0.entry(id).or_default().push(path.to_owned());
        }
    }
    /// Whether the name `path` goes, in this spelling or another. Without `probe`, a file with
    /// several names has only the one spelling, as a test of others writes to the directory.
    fn has(&self, path: &Path, probe: bool) -> io::Result<bool> {
        let names = id(path).and_then(|id| self.0.get(&id));
        for old in names.into_iter().flatten() {
            if old == path || (probe || only_id(path).is_some()) && same_entry(old, path)? {
                return Ok(true);
            }
        }
        Ok(false)
    }
}
/// A name whose file is gone.
struct Left {
    path: PathBuf,
    /// The directory that held it. The name can lead to another one by now, through a link that
    /// the patch made.
    from: Option<Id>,
    /// Whether nothing needs to be said about it.
    told: bool,
}
#[derive(Default)]
struct Lost {
    names: Vec<Left>,
    /// How many of them each directory had, with those below it.
    above: HashMap<PathBuf, usize>,
}
impl Lost {
    fn add(&mut self, name: Left) {
        for dir in above(&name.path) {
            *self.above.entry(dir.to_owned()).or_default() += 1;
        }
        self.names.push(name);
    }
    /// `name` has been taken from the list.
    fn forget(&mut self, name: &Left) {
        for dir in above(&name.path) {
            if let Some(count) = self.above.get_mut(dir) {
                *count -= 1;
                if *count == 0 {
                    self.above.remove(dir);
                }
            }
        }
    }
}
/// The changes that wait. The names in one Git patch are those before all of it, so
/// `a` can become `b` while `b` becomes `a`. A name that goes is free for the parts of the patch
/// that follow, and so is the place of a directory whose files all go.
#[derive(Default)]
pub(crate) struct Later<'a> {
    pub keeper: Option<Keeper<'a>>,
    changes: Vec<Change>,
    /// The names that the changes make a file of.
    made: HashSet<PathBuf>,
    /// The symbolic links among them.
    links: HashSet<PathBuf>,
    /// The names that go.
    gone: Gone,
    /// The files that change under their own names.
    edited: HashSet<PathBuf>,
    /// The files that have the names in `made` now.
    ids: HashSet<Id>,
    /// Rejects for places whose directory a change that waits makes.
    rejects: Vec<(PathBuf, PathBuf, Vec<u8>)>,
    /// Whether the changes are only checked.
    pub dry: bool,
    /// The files that are gone, and whose directories may be empty.
    lost: Lost,
    /// What to say about them at the end.
    pub removed: Vec<Vec<u8>>,
}
impl Later<'_> {
    pub fn push(&mut self, change: Change, edits: bool) {
        if !matches!(change.what, What::Remove) {
            if !self.strays(&change.target) {
                self.ids.extend(only_id(&change.target));
            }
            self.made.insert(change.target.clone());
        }
        if matches!(&change.what, What::Write { look, .. } if look.link) {
            self.links.insert(change.target.clone());
        }
        if let Some(old) = change.gone().filter(|old| !self.strays(old)) {
            self.gone.add(old);
        }
        if edits {
            self.edited.insert(change.target.clone());
        }
        self.changes.push(change);
    }
    /// The file that a name in the patch stands for. A link that waits counts, and one that
    /// goes does not. If the file system has the name of a link that waits in another spelling,
    /// the folder that the name needs is in the link's way.
    pub fn relative(&self, name: &Path, strip: Option<usize>) -> Result<PathBuf, Unusable> {
        relative(name, strip, |dir| {
            self.links.contains(dir) || dir.is_symlink() && !self.frees(dir)
        })
    }
    /// Whether a change that waits makes a file with the name `path`.
    pub fn makes(&self, path: &Path) -> bool {
        self.made.contains(path)
    }
    /// The same, or whether one changes the file that is there.
    pub fn touches(&self, path: &Path) -> bool {
        self.makes(path)
            || only_id(path).is_some_and(|id| self.ids.contains(&id)) && !self.strays(path)
    }
    /// Whether `path` leads through a link that goes. The file found there now is then another
    /// one than the file that has the name after the changes.
    pub fn strays(&self, path: &Path) -> bool {
        let lost = |dir: &Path| dir.is_symlink() && self.goes(dir) && !self.links.contains(dir);
        !self.gone.0.is_empty() && path.ancestors().skip(1).any(lost)
    }
    /// Whether the changes that wait leave no file at `path`: the name goes, or that of a
    /// directory above it, or all that is in a directory there.
    pub fn frees(&self, path: &Path) -> bool {
        if self.gone.0.is_empty() || self.touches(path) {
            return false;
        }
        path.ancestors()
            .any(|name| self.goes(name) && !self.touches(name))
            || self.empties(path)
    }
    fn goes(&self, path: &Path) -> bool {
        self.gone.has(path, !self.dry).unwrap_or(false)
    }
    fn empties(&self, dir: &Path) -> bool {
        let waiting = self.keeper.iter().flat_map(|keeper| &keeper.waiting);
        dir.symlink_metadata().is_ok_and(|m| m.is_dir())
            && !self.made.iter().any(|made| made.starts_with(dir))
            && !waiting.map(|b| &b.path).any(|path| path.starts_with(dir))
            && self.lists_only_gone(dir)
    }
    fn lists_only_gone(&self, dir: &Path) -> bool {
        let Ok(entries) = fs::read_dir(dir) else {
            return false;
        };
        let mut some = false;
        for entry in entries {
            let Ok(path) = entry.map(|entry| entry.path()) else {
                return false;
            };
            some = self.gone.has(&path, false).unwrap_or(false)
                || !path.is_symlink() && self.lists_only_gone(&path);
            if !some {
                return false;
            }
        }
        some
    }
    /// Whether a file can be made at `path`: what will be there above it is a directory, and no
    /// file that takes a free name or gets one by a rename.
    pub fn has_room(&self, path: &Path) -> bool {
        let above = path.ancestors().skip(1);
        for dir in above.take_while(|dir| !dir.as_os_str().is_empty()) {
            if self.touches(dir) && (self.goes(dir) || !self.edits(dir)) {
                return false;
            }
            if !self.frees(dir) && dir.symlink_metadata().is_ok() {
                return dir.is_dir();
            }
        }
        true
    }
    /// Keep rejects for the file `target`. They have a place once the changes are made.
    pub fn reject(&mut self, path: PathBuf, target: &Path, text: Vec<u8>) {
        self.rejects.push((path, target.to_owned(), text));
    }
    /// Whether the file at `path` waits for a change that leaves it its name. One Git patch
    /// does not rename it too, so another patch starts where it is renamed.
    pub fn edits(&self, path: &Path) -> bool {
        self.edited.contains(path)
    }
    /// Make the changes and the backups, or none of them.
    pub fn flush(&mut self) -> io::Result<()> {
        let changes = std::mem::take(&mut self.changes);
        let Self { made, links, .. } = self;
        for names in [made, links, &mut self.edited] {
            names.clear();
        }
        self.gone.0.clear();
        self.ids.clear();
        let Some(keeper) = self.keeper.as_mut() else {
            return Ok(());
        };
        if self.dry {
            keeper.waiting.clear();
            keeper.saved.clear();
            return Ok(());
        }
        let mut room = Room::default();
        let backups = match make(&changes, keeper, &mut room) {
            Ok(backups) => backups,
            Err(e) => {
                room.undo();
                keeper.waiting.clear();
                self.rejects.clear();
                return Err(e);
            }
        };
        for change in &changes {
            keeper.files.take(&change.target);
        }
        for (target, path) in backups {
            keeper.files.add_backup(&path, target.clone());
            keeper.saved.insert(target, Saved::At(path));
        }
        for left in room.finish()? {
            self.lost.add(left);
        }
        for (path, target, text) in self.rejects.drain(..) {
            let place = keeper.files.hold(path.clone(), false, &target)?;
            keeper.files.reject(place).1.extend(text);
            keeper.files.announce(place, path);
        }
        Ok(())
    }
    /// Make room for a file at `path`, if that was a directory of files that are gone. Other
    /// directories stay until `tidy`, since a part of the patch that follows can put a file into
    /// them, and they keep their mode and owner.
    pub fn vacate(&mut self, path: &Path) {
        if !self.lost.above.contains_key(path) {
            return;
        }
        let names = std::mem::take(&mut self.lost.names).into_iter();
        let (below, others): (Vec<_>, _) =
            names.partition(|left| left.path != path && left.path.starts_with(path));
        self.lost.names = others;
        for left in below {
            self.remove_empty(left, path);
        }
        // The directories above are still to be looked at, if no file comes.
        self.lost.add(Left {
            path: path.to_owned(),
            from: holder(path),
            told: true,
        });
    }
    /// Remove the directories that have nothing left in them.
    pub fn tidy(&mut self) {
        for left in std::mem::take(&mut self.lost.names) {
            self.remove_empty(left, Path::new(""));
        }
    }
    /// Remove the empty directories above a name, from `top` on, but none that had another one
    /// of the files that are gone.
    fn remove_empty(&mut self, left: Left, top: &Path) {
        self.lost.forget(&left);
        let Some(keeper) = &self.keeper else { return };
        // The name can belong to another file by now.
        if left.path.symlink_metadata().is_ok_and(|m| !m.is_dir()) {
            return;
        }
        let quoted = |path: &Path| crate::session::quoted(keeper.quoting, path.as_os_str().as_bytes());
        let mut say = |what: &[u8], path: &Path| self.removed.push([what, &quoted(path)].concat());
        if !left.told {
            say(b"Removing file ", &left.path);
        }
        if left.from.is_none() || holder(&left.path) != left.from {
            return;
        }
        for dir in above(&left.path).take_while(|dir| dir.starts_with(top)) {
            if self.lost.above.contains_key(dir) || fs::remove_dir(dir).is_err() {
                break;
            }
            say(b"Removed empty directory ", dir);
        }
    }
}
/// Write all of the results, and move them to their places when they are all there. Return
/// the files that got a backup, each with its name.
fn make(
    changes: &[Change],
    keeper: &mut Keeper,
    room: &mut Room,
) -> io::Result<Vec<(PathBuf, PathBuf)>> {
    let mut gone = Gone::default();
    for path in changes.iter().filter_map(Change::gone) {
        gone.add(path);
    }
    if !gone.0.is_empty() {
        let targets = results(changes).map(|change| &change.target);
        for path in targets.chain(keeper.waiting.iter().map(|b| &b.path)) {
            room.clear_way(path, &gone)?;
        }
    }
    for change in changes {
        keeper.files.clear(&change.target)?;
    }
    save(changes, &gone, keeper)?;
    room.alone = results(changes).count() + keeper.waiting.len() <= 1;
    for change in changes {
        let target = &change.target;
        let result = match &change.what {
            What::Write { bytes, look } => room.stage(target, bytes, look.clone()),
            What::Mode(_) => room.hold(target).map(drop),
            What::Remove => Ok(()),
        };
        result.map_err(|e| match &change.what {
            What::Write { look, .. } if look.link => {
                crate::session::os_reason("create symbolic link", target.as_os_str(), &e)
            }
            _ => unmade(target, e),
        })?;
    }
    let mut backups = vec![];
    for backup in std::mem::take(&mut keeper.waiting) {
        let Backup { target, path, .. } = backup;
        if keeper.through_link(&path, &target)? {
            return Err(unmade(&path, io::ErrorKind::CrossesDevices.into()));
        }
        let mut names = numbered(&target)?;
        let mut path = path;
        // The name can be that of a file of the patch, or of one that these changes make.
        loop {
            // A number that is taken after all is another spelling's, or in a directory that
            // cannot be listed.
            let taken = is_numbered(&path, &target) && id(&path).is_some();
            if !taken && keeper.files.allows(&path) {
                // The backup of a link may replace one, as nothing is written through it.
                let link = backup.look.link;
                if fs::symlink_metadata(&path)
                    .is_ok_and(|m| !m.is_file() && !(link && m.is_symlink()))
                {
                    return Err(invalid("not a regular file"));
                }
                match room.stage(&path, &backup.text, backup.look.clone()) {
                    Ok(()) => break,
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                    Err(e) => return Err(unmade(&path, e)),
                }
            }
            path = names.next().ok_or_else(|| one_place(&target))?;
        }
        backups.push((target, path));
    }
    for old in changes.iter().filter_map(Change::gone) {
        room.put_aside(old, old)?;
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
/// The changes that make a file.
fn results(changes: &[Change]) -> impl Iterator<Item = &Change> {
    changes.iter().filter(|c| !matches!(c.what, What::Remove))
}
fn unmade(path: &Path, e: io::Error) -> io::Error {
    if e.kind() == io::ErrorKind::AlreadyExists {
        return one_place(path);
    }
    crate::session::os_reason("create file", path.as_os_str(), &e)
}
/// Keep the files that others replace, unless the changes rename or delete them.
fn save(changes: &[Change], gone: &Gone, keeper: &mut Keeper) -> io::Result<()> {
    for change in changes {
        let target = &change.target;
        let (What::Write { bytes, look }, Some(kind)) = (&change.what, change.over) else {
            continue;
        };
        if gone.has(target, true)? {
            continue;
        }
        let before = text_of(target, kind)?;
        if before != *bytes || look.link != (kind == Kind::Link) {
            keeper.keep(target, &before, Some(kind), true)?;
        }
    }
    Ok(())
}
