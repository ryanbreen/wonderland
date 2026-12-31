//! Changes to the settings of a web server that can be taken back. Copies of the files are on
//! the disk before the first of them changes, so also a run that is cut off can be undone. Beside
//! them is what waxseal wrote, as a checksum: what somebody else changed since stays as it is.
use crate::site::Kind;
use crate::{files, talk::shown, talk::Talk, Failure, Run};
use bu_json::Json;
use std::collections::BTreeMap;
use std::fs::Metadata;
use std::io::{self, ErrorKind};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// Changes that are not finished, in the folder for work.
const OPEN: &str = "changes/unfinished";
/// Those that are, each in a folder with the time as its name.
const DONE: &str = "changes";
/// Copies that nobody needs, on their way out. Whatever is here can go.
const GONE: &str = "gone";
/// What the name of a folder begins with whose copies are for the user.
const LEFT: &str = "left-";
/// What is in such a folder: the web server, and the paths with the names of their copies.
const LIST: &str = "files.json";

/// The files that change together, with their new contents.
pub type Changes = BTreeMap<PathBuf, New>;
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum New {
    Text(Vec<u8>),
    /// The same, made out of these files, and for nobody who may not read all of them. If this
    /// one is not there yet, it gets the mode, the owner, and the group of the first.
    Made(Vec<u8>, Vec<PathBuf>),
    /// What was there before, and its copy. If the file is gone, it gets the mode, the owner, and
    /// the group of that one.
    Back(Vec<u8>, PathBuf),
    /// A symbolic link to this.
    Link(PathBuf),
    Gone,
}

/// What is at a path, or was there.
#[derive(Clone, Debug, PartialEq, Eq)]
enum State {
    Nothing,
    /// The checksum of a text.
    Text(String),
    Link(PathBuf),
}
fn sum(bytes: &[u8]) -> String {
    let sum = bu_cipher::hash(256, bytes);
    sum.iter().map(|byte| format!("{byte:02x}")).collect()
}
impl State {
    fn of(new: &New) -> Self {
        match new {
            New::Text(text) | New::Made(text, _) | New::Back(text, _) => Self::Text(sum(text)),
            New::Link(to) => Self::Link(to.clone()),
            New::Gone => Self::Nothing,
        }
    }
    /// Whether it is so now.
    fn is_at(&self, path: &Path) -> bool {
        match self {
            Self::Nothing => {
                let there = std::fs::symlink_metadata(path);
                there.is_err_and(|error| error.kind() == ErrorKind::NotFound)
            }
            Self::Text(own) => files::read(path).is_ok_and(|text| sum(&text) == *own),
            Self::Link(to) => std::fs::read_link(path).is_ok_and(|own| own == *to),
        }
    }
    fn json(&self) -> Json {
        match self {
            Self::Nothing => Json::Null,
            Self::Text(sum) => Json::object([("sha256", sum.as_str().into())]),
            Self::Link(to) => Json::object([("link", shown(to).into())]),
        }
    }
    fn read(json: &Json) -> Option<Self> {
        let Json::Object(own) = json else {
            return matches!(json, Json::Null).then_some(Self::Nothing);
        };
        match (own.get("sha256"), own.get("link")) {
            (Some(Json::String(sum)), None) => Some(Self::Text(sum.clone())),
            (None, Some(Json::String(to))) => Some(Self::Link(to.into())),
            _ => None,
        }
    }
}

/// One file of a change.
struct Entry {
    path: PathBuf,
    old: State,
    new: State,
    /// The old text, if there was one.
    copy: PathBuf,
}
enum Way {
    /// It is as it was before the change.
    Done,
    Back(New),
    /// It is not as waxseal wrote it, or there is no whole copy of what was there.
    Stays,
}
impl Entry {
    /// How to take this back. What other steps put there first counts as there.
    fn way(&self, first: &Changes) -> Way {
        let is = |state: &State| match first.get(&self.path) {
            Some(new) => State::of(new) == *state,
            None => state.is_at(&self.path),
        };
        if is(&self.old) {
            return Way::Done;
        }
        if !is(&self.new) {
            return Way::Stays;
        }
        match &self.old {
            State::Nothing => Way::Back(New::Gone),
            State::Link(to) => Way::Back(New::Link(to.clone())),
            State::Text(own) => match files::read(&self.copy) {
                Ok(text) if sum(&text) == *own => Way::Back(New::Back(text, self.copy.clone())),
                _ => Way::Stays,
            },
        }
    }
    /// Tell the user of a file that stays, whose copies are in this folder now.
    fn tell(&self, talk: &Talk, folder: &Path) {
        let copy = folder.join(self.copy.file_name().unwrap_or_default());
        let before = match &self.old {
            State::Nothing => "Before that, it was not there.".into(),
            State::Link(to) => format!("Before that, it was a link to {}.", shown(to)),
            State::Text(_) => format!("What it was before that is in {}", shown(&copy)),
        };
        talk.warning(&format!(
            "{} is no longer as {} wrote it, so it stays as it is now. {before}",
            shown(&self.path),
            crate::NAME
        ));
    }
}

/// Changes that are made, and that go back unless they are kept.
pub struct Open<'r> {
    run: &'r Run<'r>,
    folder: PathBuf,
    kept: bool,
}
impl Open<'_> {
    /// Make these the state to go back to with a rollback.
    pub fn keep(self) -> Result<(), Failure> {
        self.end(|folder| rename(folder, "").map(drop))
    }
    /// Let them be, with no way back.
    pub fn settle(self) -> Result<(), Failure> {
        self.end(forget)
    }
    fn end(mut self, act: impl FnOnce(&Path) -> io::Result<()>) -> Result<(), Failure> {
        let done = act(&self.folder);
        self.kept = done.is_ok();
        done.map_err(|error| Failure::io(&shown(&self.folder), &error))
    }
}
impl Drop for Open<'_> {
    fn drop(&mut self) {
        if self.kept {
            return;
        }
        let _calm = crate::stop::later();
        if let Err(error) = back(self.run.talk, &self.folder) {
            self.run.talk.error(&format!(
                "The settings of the web server could not be put back: {error}. Their copies are \
                 in {}",
                shown(&self.folder)
            ));
        }
    }
}

/// Give a folder the time as its name, behind these words.
fn rename(folder: &Path, words: &str) -> io::Result<PathBuf> {
    let above = folder.parent().unwrap_or(Path::new("."));
    let mut time = crate::clock::now();
    let place = loop {
        let place = above.join(format!("{words}{time}"));
        if !place.exists() {
            break place;
        }
        // Two in the same second.
        time += 1;
    };
    std::fs::rename(folder, &place)?;
    files::sync(above)?;
    Ok(place)
}
/// Delete copies that nobody needs. They go in one step, so that no run finds only some.
fn forget(folder: &Path) -> io::Result<()> {
    let gone = folder.with_file_name(GONE);
    match std::fs::remove_dir_all(&gone) {
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    std::fs::rename(folder, &gone)?;
    files::sync(folder.parent().unwrap_or(Path::new(".")))?;
    // What stays goes the next time.
    let _ = std::fs::remove_dir_all(&gone);
    Ok(())
}
/// End with a folder: its copies go, but for those of files that stay.
fn close(talk: &Talk, folder: &Path, stays: &[Entry]) -> io::Result<()> {
    if stays.is_empty() {
        return forget(folder);
    }
    let place = rename(folder, LEFT)?;
    stays.iter().for_each(|entry| entry.tell(talk, &place));
    Ok(())
}

/// Take back what a run left that was cut off.
pub fn mend(run: &Run) -> Result<(), Failure> {
    let folder = run.folders.work.join(OPEN);
    if !folder.exists() {
        return Ok(());
    }
    if folder.join(LIST).exists() {
        run.talk.warning(
            "The last run was cut off while it changed the settings of the web server. They go \
             back to what they were.",
        );
    }
    back(run.talk, &folder).map_err(|error| Failure::Plain(format!("{}: {error}", shown(&folder))))
}

/// Put new files in the place of old ones. Links are followed, so that they stay links.
pub fn change<'r>(run: &'r Run<'r>, kind: Kind, changes: &Changes) -> Result<Open<'r>, Failure> {
    let folder = run.folders.work.join(OPEN);
    let wrong = |path: &Path| {
        let path = shown(path);
        move |error: io::Error| Failure::io(&path, &error)
    };
    // It has the copies of changes that could not be taken back.
    if folder.join(LIST).exists() {
        return Err(wrong(&folder)(ErrorKind::AlreadyExists.into()));
    }
    // The processes of the server can belong to another user, whatever our umask.
    let mask = bu_sys::replace_umask(0o022);
    let made = begin(&folder, kind, changes);
    let open = Open {
        run,
        folder,
        kept: false,
    };
    let made = made.map_err(wrong(&open.folder)).and_then(|()| {
        let mut all = changes.iter();
        all.try_for_each(|(path, new)| put(path, new).map_err(wrong(path)))
    });
    bu_sys::replace_umask(mask);
    made.map(|()| open)
}
fn begin(folder: &Path, kind: Kind, changes: &Changes) -> io::Result<()> {
    files::make(folder, 0o700)?;
    let mut list = Vec::new();
    for (index, (path, new)) in changes.iter().enumerate() {
        let name = path.to_str().ok_or_else(|| {
            io::Error::new(ErrorKind::InvalidInput, "the name of a file is not UTF-8")
        })?;
        let old = match std::fs::symlink_metadata(path) {
            Ok(there) if there.is_symlink() && *new == New::Gone => {
                State::Link(std::fs::read_link(path)?)
            }
            Ok(_) => {
                let text = files::read(path)?;
                // It has the mode and the owner of the file, for one that goes away. Nobody
                // else gets into the folder.
                let like = std::fs::metadata(path)?;
                let like = (&like, like.mode());
                files::replace_like(&folder.join(index.to_string()), &text, Some(like))?;
                State::Text(sum(&text))
            }
            Err(error) if error.kind() == ErrorKind::NotFound => State::Nothing,
            Err(error) => return Err(error),
        };
        list.push(Json::object([
            ("path", name.into()),
            ("copy", index.to_string().into()),
            ("old", old.json()),
            ("new", State::of(new).json()),
        ]));
    }
    let list = Json::object([("server", kind.name().into()), ("files", Json::Array(list))]);
    // Without the list there is nothing to go back to, and nothing has changed yet. So it is
    // there as a whole or not at all.
    files::replace(&folder.join(LIST), list.to_string().as_bytes(), 0o600)
}
fn put(path: &Path, new: &New) -> io::Result<()> {
    let above = path.parent().unwrap_or(Path::new("."));
    let (text, first, all) = match new {
        New::Text(text) => (text, None, &[][..]),
        New::Made(text, all) => (text, all.first(), &all[..]),
        New::Back(text, copy) => (text, Some(copy), &[][..]),
        New::Link(to) => {
            files::make(above, 0o755)?;
            std::os::unix::fs::symlink(to, path)?;
            return files::sync(above);
        }
        New::Gone => {
            return match std::fs::remove_file(path) {
                Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
                Err(error) => Err(error),
                Ok(()) => files::sync(above),
            }
        }
    };
    files::make(above, 0o755)?;
    let path = match std::fs::canonicalize(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => path.to_path_buf(),
        found => found?,
    };
    let like = match std::fs::metadata(&path) {
        Err(error) if error.kind() == ErrorKind::NotFound => {
            first.map(std::fs::metadata).transpose()?
        }
        found => Some(found?),
    };
    let mut mode = like.as_ref().map_or(0, MetadataExt::mode);
    if let Some(like) = &like {
        for from in all {
            mode = closed(like, mode, &std::fs::metadata(from)?).ok_or_else(|| {
                io::Error::new(
                    ErrorKind::PermissionDenied,
                    format!(
                        "it belongs to another user than {}, whose text would go into it, and \
                         which not everybody may read",
                        shown(from)
                    ),
                )
            })?;
        }
    }
    files::replace_like(&path, text, like.as_ref().map(|like| (like, mode)))
}
/// The mode for a file that gets text of another: nobody can read it there who cannot read it
/// here. None if that is its owner.
fn closed(file: &Metadata, mode: u32, from: &Metadata) -> Option<u32> {
    let others = from.mode() & 0o4 != 0;
    let group = match file.gid() == from.gid() {
        true => from.mode() & 0o40 != 0,
        false => others,
    };
    let keep = |may: bool, bits: u32| if may { bits } else { 0 };
    let mode = mode & (0o7700 | keep(group, 0o70) | keep(others, 0o7));
    (others || file.uid() == from.uid()).then_some(mode)
}

/// The web server of a change, and its files. None if it was cut off before the first change.
fn list(folder: &Path) -> io::Result<Option<(Kind, Vec<Entry>)>> {
    let text = match files::read(&folder.join(LIST)) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        text => text?,
    };
    let read = || {
        let Json::Object(list) = Json::parse(std::str::from_utf8(&text).ok()?).ok()? else {
            return None;
        };
        let (Json::String(kind), Json::Array(all)) = (list.get("server")?, list.get("files")?)
        else {
            return None;
        };
        let entry = |one: &Json| {
            let Json::Object(one) = one else {
                return None;
            };
            let (Json::String(path), Json::String(copy)) = (one.get("path")?, one.get("copy")?)
            else {
                return None;
            };
            Some(Entry {
                path: path.into(),
                old: State::read(one.get("old")?)?,
                new: State::read(one.get("new")?)?,
                copy: folder.join(copy),
            })
        };
        Some((
            Kind::named(kind)?,
            all.iter().map(entry).collect::<Option<_>>()?,
        ))
    };
    let odd = || io::Error::new(ErrorKind::InvalidData, "the list of its files is damaged");
    read().ok_or_else(odd).map(Some)
}
/// Put back what is still as waxseal wrote it. This can be cut off, and begin again.
fn back(talk: &Talk, folder: &Path) -> io::Result<()> {
    if !folder.exists() {
        return Ok(());
    }
    let all = match list(folder) {
        Ok(Some((_, all))) => all,
        Ok(None) => return forget(folder),
        Err(error) if error.kind() == ErrorKind::InvalidData => {
            // It would be in the way of each later run.
            let place = rename(folder, LEFT)?;
            talk.error(&format!(
                "{error}, so none of them goes back. Their copies are in {}",
                shown(&place)
            ));
            return Ok(());
        }
        Err(error) => return Err(error),
    };
    let mut stays = Vec::new();
    for entry in all {
        files::sweep(&entry.path);
        match entry.way(&Changes::new()) {
            Way::Done => {}
            Way::Back(new) => put(&entry.path, &new)?,
            Way::Stays => stays.push(entry),
        }
    }
    close(talk, folder, &stays)
}

/// How to take back the last changes of one web server.
#[derive(Default)]
pub struct Undo {
    pub changes: Changes,
    /// The folders with their copies, and the files that stay.
    folders: Vec<(PathBuf, Vec<Entry>)>,
}
impl Undo {
    /// The changes are made, and the server took them.
    pub fn finish(self, run: &Run) -> Result<(), Failure> {
        for (folder, stays) in self.folders {
            let done = close(run.talk, &folder, &stays);
            done.map_err(|error| Failure::io(&shown(&folder), &error))?;
        }
        Ok(())
    }
}
/// How to take back the last changes that were kept, as many as wished.
pub fn rollback(run: &Run, count: usize) -> Result<BTreeMap<Kind, Undo>, Failure> {
    let done = run.folders.work.join(DONE);
    let entries = std::fs::read_dir(&done).into_iter().flatten().flatten();
    let mut all: Vec<_> = entries
        .filter(|entry| entry.path().join(LIST).is_file())
        .filter_map(|entry| {
            Some((
                entry.file_name().to_str()?.parse::<i64>().ok()?,
                entry.path(),
            ))
        })
        .collect();
    all.sort();
    if all.is_empty() {
        run.talk.warning(&format!(
            "There is nothing to take back: {} has changed no settings of a web server.",
            crate::title()
        ));
    } else if all.len() < count {
        run.talk.warning(&format!(
            "Of the last {count} changes, only {} can be taken back.",
            all.len()
        ));
    }
    let mut undo: BTreeMap<Kind, Undo> = BTreeMap::new();
    for (_, folder) in all.into_iter().rev().take(count) {
        let found = list(&folder);
        let found =
            found.map_err(|error| Failure::Plain(format!("{}: {error}", shown(&folder))))?;
        let Some((kind, all)) = found else {
            continue;
        };
        let own = undo.entry(kind).or_default();
        let mut stays = Vec::new();
        for entry in all {
            match entry.way(&own.changes) {
                Way::Done => {}
                Way::Back(new) => {
                    own.changes.insert(entry.path, new);
                }
                Way::Stays => stays.push(entry),
            }
        }
        own.folders.push((folder, stays));
    }
    Ok(undo)
}

#[cfg(test)]
mod tests;
