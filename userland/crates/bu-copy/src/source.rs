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

fn replaced() -> io::Error {
    io::Error::other("another file has taken its name")
}

/// Open the directory at `place`, or remove anything else. With `expected` it has to be the
/// directory that was copied.
fn visit(place: Place, expected: Option<Id>) -> io::Result<Visit> {
    let status = place.status()?;
    if !status.is_dir() {
        if expected.is_some() {
            // Nobody has copied what is there now.
            return Err(replaced());
        }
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
    /// stays, with the directories above it, and the rest goes. No more than two directories
    /// stay open, so a low limit of descriptors is enough for any depth.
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
        // The directory above the open one, until something in that one was a directory. One
        // that cannot be searched has no way up, and then nothing in it was opened either.
        let mut parent: Option<fs::File> = None;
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
                    parent = open.replace(dir);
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
                let (done, seen) = match levels.pop() {
                    Some(level) => (level.kept, level.id),
                    None => (true, id(m)),
                };
                let above = levels.last().map(|level| {
                    if let Some(dir) = parent.take() {
                        return Ok(dir);
                    }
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
                    // Another program can have moved it away and put its own there.
                    let same =
                        place
                            .status()
                            .and_then(|now| match (now.st_dev, now.st_ino) == seen {
                                true => Ok(()),
                                false => Err(replaced()),
                            });
                    match same.and_then(|()| place.remove(true)) {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("bu-copy-{name}-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        dir
    }

    #[test]
    fn a_file_in_the_place_of_the_source_stays() {
        let dir = folder("replaced");
        let source = dir.join("source");
        fs::create_dir(&source).unwrap();
        let seen = fs::symlink_metadata(&source).unwrap();
        fs::remove_dir(&source).unwrap();
        fs::write(&source, "new").unwrap();
        let engine = Engine::new(Options::moving());
        engine.remove_tree(&source, &seen).unwrap_err();
        assert_eq!(fs::read(&source).unwrap(), b"new");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_directory_without_a_way_up_goes_too() {
        let dir = folder("no-search");
        let source = dir.join("source");
        for name in ["a/b/c", "a/d/e", "f"] {
            let path = source.join(name);
            fs::create_dir_all(&path).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o400)).unwrap();
            fs::write(path.with_file_name("text"), "text").unwrap();
        }
        let seen = fs::symlink_metadata(&source).unwrap();
        let engine = Engine::new(Options::moving());
        engine.remove_tree(&source, &seen).unwrap();
        assert!(!source.exists());
        fs::remove_dir(&dir).unwrap();
    }

    /// Another program moves a folder away while its files go, and makes one of its own.
    #[test]
    fn a_new_folder_in_the_place_of_one_that_moved_stays() {
        let dir = folder("moved");
        let source = dir.join("source");
        fs::create_dir_all(source.join("a")).unwrap();
        fs::write(source.join("a/file"), "").unwrap();
        let seen = fs::symlink_metadata(&source).unwrap();
        let mut engine = Engine::new(Options::moving());
        engine.options.report = Some(|path, _, _, _| {
            if path.ends_with("a/file") {
                let folder = path.parent().unwrap();
                fs::rename(folder, folder.with_file_name("elsewhere")).unwrap();
                fs::create_dir(folder).unwrap();
            }
        });
        engine.remove_tree(&source, &seen).unwrap_err();
        assert!(source.join("a").is_dir());
        fs::remove_dir_all(&dir).unwrap();
    }
}
