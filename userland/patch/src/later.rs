//! The changes that wait until every file of a Git patch has been read, and the backups.
use crate::write::{publish, stage};
use crate::{invalid, GARBAGE};
use bu_opt::Parsed;
use std::{
    collections::{HashMap, HashSet},
    ffi::OsStr,
    fs, io,
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    time::SystemTime,
};

type Id = (u64, u64);
/// The file that a name holds, without following a link.
fn id(path: &Path) -> Option<Id> {
    let meta = path.symlink_metadata().ok()?;
    Some((meta.dev(), meta.ino()))
}
/// The same, if the file has no other name. Two names for it are then one entry in a
/// directory that takes no account of case.
fn only_id(path: &Path) -> Option<Id> {
    let meta = path.symlink_metadata().ok()?;
    (meta.nlink() == 1).then(|| (meta.dev(), meta.ino()))
}
/// Whether two names are one entry, as README and Readme can be.
pub(crate) fn same_entry(a: &Path, b: &Path) -> bool {
    a == b || only_id(a).is_some_and(|a| Some(a) == only_id(b))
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

/// Keeps the old contents of files.
pub(crate) struct Keeper<'a> {
    pub options: &'a Parsed<'a>,
    pub plan: bu_copy::Backup,
    pub quoting: bu_quote::Style,
    /// The files that have their backup, and its name.
    saved: HashMap<PathBuf, Option<PathBuf>>,
}
impl<'a> Keeper<'a> {
    pub fn new(
        options: &'a Parsed<'a>,
        plan: bu_copy::Backup,
        quoting: bu_quote::Style,
    ) -> Keeper<'a> {
        Self {
            options,
            plan,
            quoting,
            saved: HashMap::new(),
        }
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
        if let Some(first) = self.saved.get(target) {
            let same = |first| fs::read(first).is_ok_and(|kept| kept == text);
            if !another || first.as_ref().is_none_or(same) {
                return Ok(false);
            }
            path = bu_copy::Backup::Numbered.name(target)?;
        }
        self.saved.insert(target.to_owned(), path.clone());
        let Some(path) = path else {
            return Ok(true);
        };
        if path == target {
            return Err(invalid("backup file is the input file"));
        }
        make_parent(&path)?;
        let meta = exists.then(|| fs::metadata(target));
        let time = meta.and_then(|m| m.and_then(|m| m.modified()).ok());
        publish(&path, text, exists.then_some(target), time)?;
        Ok(true)
    }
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
    Write {
        bytes: Vec<u8>,
        /// Where the owner and the mode come from.
        like: Option<fs::Metadata>,
        time: Option<SystemTime>,
        mode: Option<u32>,
    },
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
    /// Make the changes. Until all of the new files are written, no old one is touched.
    pub fn flush(&mut self) -> io::Result<()> {
        let changes = std::mem::take(&mut self.changes);
        for names in [&mut self.made, &mut self.gone, &mut self.edited] {
            names.clear();
        }
        self.ids.clear();
        let Some(keeper) = self.keeper.as_mut().filter(|_| !changes.is_empty()) else {
            return Ok(());
        };
        let mut staged: Vec<Option<PathBuf>> = vec![];
        let ready = changes
            .iter()
            .try_for_each(|change| {
                staged.push(write_beside(change)?);
                Ok(())
            })
            .and_then(|()| save(&changes, keeper));
        if ready.is_err() {
            for file in staged.into_iter().flatten() {
                let _ = fs::remove_file(file);
            }
            return ready;
        }
        let placed = place(&changes, staged)?;
        for change in &changes {
            if let What::Mode(bits) = change.what {
                fs::set_permissions(&change.target, fs::Permissions::from_mode(bits))?;
            }
        }
        // The new files have been made just now, so an old name that holds one of them is
        // another spelling of the new name.
        let new: HashMap<Id, &Path> = placed.iter().filter_map(|&p| Some((id(p)?, p))).collect();
        let backups: HashSet<_> = keeper.saved.values().flatten().collect();
        let mut done = HashSet::new();
        for gone in changes.iter().filter_map(Change::gone) {
            // The name can belong to another file by now.
            if placed.contains(gone.as_path()) || backups.contains(gone) || !done.insert(gone) {
                continue;
            }
            if let Some(target) = id(gone).and_then(|id| new.get(&id)) {
                fs::rename(gone, target)?;
                continue;
            }
            match fs::remove_file(gone) {
                // Another spelling of the name took it away.
                Err(e) if e.kind() == io::ErrorKind::NotFound && id(gone).is_none() => continue,
                result => result?,
            }
            let quoted = |path: &Path| keeper.quoting.quote_bytes(path.as_os_str().as_bytes());
            let mut say =
                |what: &[u8], path: &Path| self.removed.push([what, &quoted(path)].concat());
            say(b"Removing file ", gone);
            for dir in remove_empty(gone) {
                say(b"Removed empty directory ", &dir);
            }
        }
        Ok(())
    }
}
/// Write the new file of a change under another name in the same directory.
fn write_beside(change: &Change) -> io::Result<Option<PathBuf>> {
    let What::Write {
        bytes,
        like,
        time,
        mode,
    } = &change.what
    else {
        return Ok(None);
    };
    if fs::symlink_metadata(&change.target).is_err() {
        make_parent(&change.target)?;
    }
    let staged = stage(&change.target, bytes, like.as_ref(), *mode, *time);
    let named = |e| crate::session::os_reason("create file", change.target.as_os_str(), &e);
    staged.map(Some).map_err(named)
}
/// Keep the files that others replace, unless the changes rename or delete them.
fn save(changes: &[Change], keeper: &mut Keeper) -> io::Result<()> {
    let gone = || changes.iter().filter_map(Change::gone);
    let names: HashSet<_> = gone().collect();
    let ids: HashSet<_> = gone().filter_map(|path| only_id(path)).collect();
    for change in changes.iter().filter(|c| c.over) {
        let target = &change.target;
        let What::Write { bytes, .. } = &change.what else {
            continue;
        };
        if names.contains(target) || only_id(target).is_some_and(|id| ids.contains(&id)) {
            continue;
        }
        let before = fs::read(target)?;
        if before != *bytes {
            keeper.keep(target, &before, true, true)?;
        }
    }
    Ok(())
}
/// Put the new files in place, and return their names. A file whose name another file
/// takes goes to its own new name first.
fn place(changes: &[Change], mut staged: Vec<Option<PathBuf>>) -> io::Result<HashSet<&Path>> {
    let movers: HashMap<&Path, usize> = (changes.iter().enumerate())
        .filter_map(|(n, c)| Some((c.old.as_deref()?, n)))
        .collect();
    let mut seen = vec![false; changes.len()];
    let mut order = vec![];
    for first in 0..changes.len() {
        let begin = order.len();
        let mut next = Some(first);
        while let Some(n) = next.filter(|&n| !seen[n]) {
            seen[n] = true;
            order.push(n);
            next = movers.get(changes[n].target.as_path()).copied();
        }
        order[begin..].reverse();
    }
    let mut placed = HashSet::new();
    let mut result = Ok(());
    let mut failed = Path::new("");
    for n in order {
        let Some(file) = &staged[n] else {
            continue;
        };
        result = fs::rename(file, &changes[n].target);
        if result.is_err() {
            failed = &changes[n].target;
            break;
        }
        staged[n] = None;
        placed.insert(changes[n].target.as_path());
    }
    let Err(e) = result else {
        return Ok(placed);
    };
    for (change, file) in changes.iter().zip(staged) {
        let Some(file) = file else {
            continue;
        };
        // When two files change places, the old one can be gone already.
        if change
            .old
            .as_deref()
            .is_some_and(|old| placed.contains(old))
        {
            let (target, file) = (change.target.display(), file.display());
            eprintln!("patch: The text for {target} is in {file}");
        } else {
            let _ = fs::remove_file(file);
        }
    }
    Err(crate::session::os_reason(
        "rename to file",
        failed.as_os_str(),
        &e,
    ))
}
