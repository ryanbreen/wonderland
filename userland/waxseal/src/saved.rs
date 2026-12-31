//! Changes to the settings of a web server that can be taken back. Copies of the files are on
//! the disk before the first of them changes, so also a run that is cut off can be undone.
use crate::site::Kind;
use crate::{files, talk::shown, Failure, Run};
use bu_json::Json;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, ErrorKind};
use std::os::unix::fs::{fchown, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// Changes that are not finished, in the folder for work.
const OPEN: &str = "changes/unfinished";
/// Those that are, each in a folder with the time as its name.
const DONE: &str = "changes";
/// What is in such a folder: the web server, and the paths with the names of their copies.
const LIST: &str = "files.json";

/// The files that change together, with their new contents.
pub type Changes = BTreeMap<PathBuf, New>;
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum New {
    Text(Vec<u8>),
    /// A symbolic link to this.
    Link(PathBuf),
}

/// Changes that are made, and that go back unless they are kept.
pub struct Open<'r> {
    run: &'r Run<'r>,
    folder: PathBuf,
    kept: bool,
}
impl Open<'_> {
    /// Make these the state to go back to with a rollback.
    pub fn keep(mut self) -> Result<(), Failure> {
        let done = self.run.folders.work.join(DONE);
        let kept = || {
            files::make(&done, 0o755)?;
            let mut time = crate::clock::now();
            // Two in the same second.
            while done.join(time.to_string()).exists() {
                time += 1;
            }
            std::fs::rename(&self.folder, done.join(time.to_string()))?;
            files::sync(&done)
        };
        let kept: io::Result<()> = kept();
        self.kept = kept.is_ok();
        kept.map_err(|error| Failure::io(&shown(&done), &error))
    }
}
impl Drop for Open<'_> {
    fn drop(&mut self) {
        if self.kept {
            return;
        }
        let _calm = crate::stop::later();
        if let Err(error) = back(&self.folder) {
            self.run.talk.error(&format!(
                "The settings of the web server could not be put back: {error}. Their copies are \
                 in {}",
                shown(&self.folder)
            ));
        }
    }
}

/// Take back what a run left that was cut off. True if there was something.
pub fn mend(run: &Run) -> Result<bool, Failure> {
    let folder = run.folders.work.join(OPEN);
    if !folder.exists() {
        return Ok(false);
    }
    run.talk.warning(
        "The last run was cut off while it changed the settings of the web server. They go back to \
         what they were.",
    );
    back(&folder).map_err(|error| Failure::Plain(format!("{}: {error}", shown(&folder))))?;
    Ok(true)
}

/// Put new files in the place of old ones. Links are followed, so that they stay links.
pub fn change<'r>(run: &'r Run<'r>, kind: Kind, changes: &Changes) -> Result<Open<'r>, Failure> {
    let folder = run.folders.work.join(OPEN);
    let wrong = |path: &Path| {
        let path = shown(path);
        move |error: io::Error| Failure::io(&path, &error)
    };
    let begun = begin(&folder, kind, changes);
    if let Err(error) = begun {
        let _ = std::fs::remove_dir_all(&folder);
        return Err(wrong(&folder)(error));
    }
    let open = Open {
        run,
        folder,
        kept: false,
    };
    // The processes of the server can belong to another user, whatever our umask.
    let mask = bu_sys::replace_umask(0o022);
    let mut all = changes.iter();
    let made = all.try_for_each(|(path, new)| put(path, new).map_err(wrong(path)));
    bu_sys::replace_umask(mask);
    made.map(|()| open)
}
fn begin(folder: &Path, kind: Kind, changes: &Changes) -> io::Result<()> {
    files::make(folder, 0o700)?;
    let mut list = Vec::new();
    for (index, path) in changes.keys().enumerate() {
        let name = path.to_str().ok_or_else(|| {
            io::Error::new(ErrorKind::InvalidInput, "the name of a file is not UTF-8")
        })?;
        let copy = match std::fs::symlink_metadata(path) {
            Ok(_) => {
                let copy = format!("{index}");
                files::write_new(&folder.join(&copy), &files::read(path)?, 0o600)?;
                Json::from(copy)
            }
            Err(error) if error.kind() == ErrorKind::NotFound => Json::Null,
            Err(error) => return Err(error),
        };
        list.push(Json::object([("path", name.into()), ("copy", copy)]));
    }
    let list = Json::object([("server", kind.name().into()), ("files", Json::Array(list))]);
    // Without the list there is nothing to go back to, and nothing has changed yet.
    files::write_new(&folder.join(LIST), list.to_string().as_bytes(), 0o600)?;
    files::sync(folder)
}
fn put(path: &Path, new: &New) -> io::Result<()> {
    if let Some(above) = path.parent() {
        files::make(above, 0o755)?;
    }
    let text = match new {
        New::Text(text) => text,
        New::Link(to) => return std::os::unix::fs::symlink(to, path),
    };
    let path = match std::fs::canonicalize(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => path.to_path_buf(),
        found => found?,
    };
    let old = std::fs::metadata(&path).ok();
    let mode = old
        .as_ref()
        .map_or(0o644, |old| old.permissions().mode() & 0o7777);
    files::replace(&path, text, mode)?;
    if let Some(old) = old {
        let new = std::fs::File::open(&path)?;
        let now = new.metadata()?;
        if (now.uid(), now.gid()) != (old.uid(), old.gid()) {
            fchown(&new, Some(old.uid()), Some(old.gid()))?;
            new.set_permissions(old.permissions())?;
        }
    }
    Ok(())
}
/// Put the copies back, and delete them. The web server whose settings they are comes back.
fn back(folder: &Path) -> io::Result<Option<Kind>> {
    let list = match files::read(&folder.join(LIST)) {
        // It was cut off before the first change.
        Err(error) if error.kind() == ErrorKind::NotFound => {
            return std::fs::remove_dir_all(folder).map(|()| None);
        }
        list => list?,
    };
    let odd = || io::Error::new(ErrorKind::InvalidData, "the list of its files is damaged");
    let list = std::str::from_utf8(&list).ok();
    let Some(Json::Object(list)) = list.and_then(|list| Json::parse(list).ok()) else {
        return Err(odd());
    };
    let kind = match list.get("server") {
        Some(Json::String(name)) => Kind::named(name).ok_or_else(odd)?,
        _ => return Err(odd()),
    };
    let Some(Json::Array(list)) = list.get("files") else {
        return Err(odd());
    };
    for one in list {
        let Json::Object(one) = one else {
            return Err(odd());
        };
        let (Some(Json::String(path)), Some(copy)) = (one.get("path"), one.get("copy")) else {
            return Err(odd());
        };
        let path = Path::new(path);
        match copy {
            Json::String(copy) => put(path, &New::Text(files::read(&folder.join(copy))?))?,
            _ => match std::fs::remove_file(path) {
                Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
                _ => {}
            },
        }
    }
    std::fs::remove_dir_all(folder).map(|()| Some(kind))
}

/// Take back the last changes that were kept, as many as wished. The web servers that they
/// were for come back.
pub fn rollback(run: &Run, count: usize) -> Result<BTreeSet<Kind>, Failure> {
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
    let mut kinds = BTreeSet::new();
    for (_, folder) in all.iter().rev().take(count) {
        let kind = back(folder);
        let kind = kind.map_err(|error| Failure::Plain(format!("{}: {error}", shown(folder))))?;
        kinds.extend(kind);
    }
    Ok(kinds)
}

#[test]
fn changes_go_back() {
    let place = std::env::temp_dir().join(format!("waxseal-saved-{}", std::process::id()));
    let (site, link, new) = (
        place.join("site"),
        place.join("link"),
        place.join("more/new"),
    );
    std::fs::create_dir_all(&place).unwrap();
    std::fs::write(&site, "old").unwrap();
    std::os::unix::fs::symlink("site", &link).unwrap();
    std::fs::set_permissions(&site, PermissionsExt::from_mode(0o640)).unwrap();
    let text = |text: &str| New::Text(text.into());
    let changes = Changes::from([(link.clone(), text("new")), (new.clone(), text("more"))]);
    let folder = place.join("open");
    begin(&folder, Kind::Apache, &changes).unwrap();
    for (path, new) in &changes {
        put(path, new).unwrap();
    }
    assert_eq!(std::fs::read(&site).unwrap(), b"new");
    assert!(link.is_symlink() && new.exists());
    assert_eq!(back(&folder).unwrap(), Some(Kind::Apache));
    assert_eq!(std::fs::read(&site).unwrap(), b"old");
    assert_eq!(std::fs::metadata(&site).unwrap().mode() & 0o777, 0o640);
    assert!(link.is_symlink() && !new.exists() && !folder.exists());
    std::fs::remove_dir_all(&place).unwrap();
}
