//! Remove a source that has moved to another file system.
use super::*;
use bu_sys::Child;

/// A directory whose entries go.
struct Level {
    id: Id,
    children: std::vec::IntoIter<Child>,
    /// An entry stays, so the directory has to stay too.
    kept: bool,
}

/// What is there, and for a directory that has to be empty first, its entries.
enum Visit {
    Gone,
    Within(fs::File, Level),
}

fn whole(path: &Path) -> Place<'_> {
    Place {
        parent: None,
        name: path,
    }
}

/// Open the directory at `place`, or remove it if it is empty, and anything else.
fn visit(place: Place, expected: Option<Id>) -> io::Result<Visit> {
    let status = place.status()?;
    if !status.is_dir() {
        place.remove(false)?;
        return Ok(Visit::Gone);
    }
    let id = (status.st_dev, status.st_ino);
    let dir = place.open_directory()?;
    bu_walk::verify_directory(&dir, expected.unwrap_or(id))?;
    let children = bu_sys::children(&dir)?.into_iter();
    let level = Level {
        id,
        children,
        kept: false,
    };
    Ok(Visit::Within(dir, level))
}

impl Engine {
    /// Remove the tree at `src`, whose directory is the one with `m`. What cannot be removed
    /// stays, with the directories above it, and the rest goes. Only the innermost directory
    /// is open, so a low limit of descriptors is enough for any depth.
    pub(super) fn remove_tree(&self, src: &Path, m: &Metadata) -> io::Result<()> {
        let mut failure: Option<(io::ErrorKind, String)> = None;
        let mut fail = |path: &Path, e: io::Error| {
            let e = cannot("remove", path)(e);
            let (_, text) = failure.get_or_insert((e.kind(), String::new()));
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(message(&e).unwrap_or_default());
        };
        let removed = |path: &Path, action| {
            if let Some(report) = self.options.report {
                report(path, path, None, action);
            }
        };
        let mut levels: Vec<Level> = Vec::new();
        let mut open: Option<fs::File> = None;
        let mut path = src.to_owned();
        loop {
            let place = match &open {
                Some(dir) => Place {
                    parent: Some(dir),
                    name: Path::new(path.file_name().unwrap_or_default()),
                },
                None => whole(&path),
            };
            let expected = levels.is_empty().then(|| id(m));
            let mut kept = match visit(place, expected) {
                Ok(Visit::Gone) => {
                    removed(&path, Action::Removed);
                    false
                }
                Ok(Visit::Within(dir, level)) => {
                    open = Some(dir);
                    levels.push(level);
                    // The first turn below is for its first entry.
                    path.push("entry");
                    false
                }
                Err(e) => {
                    fail(&path, e);
                    true
                }
            };
            loop {
                let Some(level) = levels.last_mut() else {
                    return match failure {
                        Some((kind, text)) => Err(said(kind, text)),
                        None => Ok(()),
                    };
                };
                level.kept |= kept;
                if let Some(child) = level.children.next() {
                    path.set_file_name(child.name);
                    break;
                }
                path.pop();
                let done = levels.pop().is_some_and(|level| level.kept);
                let above = levels.last().map(|level| {
                    let up = Place {
                        parent: open.as_ref(),
                        name: Path::new(".."),
                    };
                    let dir = up.open_directory()?;
                    bu_walk::verify_directory(&dir, level.id).map(|()| dir)
                });
                open = match above.transpose() {
                    Ok(dir) => dir,
                    Err(e) => {
                        // The rest cannot be reached any more.
                        fail(&path, e);
                        levels.clear();
                        continue;
                    }
                };
                kept = done;
                if !kept {
                    let place = match &open {
                        Some(dir) => Place {
                            parent: Some(dir),
                            name: Path::new(path.file_name().unwrap_or_default()),
                        },
                        None => whole(&path),
                    };
                    match place.remove(true) {
                        Ok(()) => removed(&path, Action::RemovedDirectory),
                        Err(e) => {
                            fail(&path, e);
                            kept = true;
                        }
                    }
                }
            }
        }
    }
}
