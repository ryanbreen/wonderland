//! Deletes what a line of the list shows, and nothing else. It goes by what the scan found, not
//! by what is on the disk now: each folder on the way is opened in the one above it, without
//! following a link, and has to be the very folder that was scanned. A file that came later is
//! not deleted, and its folder stays with it.
use crate::{
    item::{DIRECTORY, EXCLUDED, KERNEL_SYSTEM, OTHER_SYSTEM},
    scan::{above_of, OPEN},
    tree::{Id, Tree},
    watch::Stop,
};
use bu_sys::Entry;
use std::{ffi::OsStr, fs::File, io, os::unix::ffi::OsStrExt, path::Path};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Answer {
    Abort,
    Ignore,
    IgnoreAll,
}

pub trait Keeper {
    /// The next one goes. It can end here.
    fn step(&mut self, tree: &mut Tree, id: Id) -> Result<(), Stop>;
    fn failed(&mut self, tree: &mut Tree, id: Id, error: &io::Error) -> Result<Answer, Stop>;
}

struct Level {
    id: Id,
    folder: Option<File>,
    /// The last child that stays.
    before: Option<Id>,
}

struct Remover<'a> {
    tree: &'a mut Tree,
    keeper: &'a mut dyn Keeper,
    quiet: bool,
}

fn entry<'a>(tree: &'a Tree, parent: &'a File, id: Id) -> Entry<'a> {
    Entry {
        parent: Some(parent),
        name: Path::new(OsStr::from_bytes(tree.name(id))),
    }
}

/// The device and the inode of a folder that was scanned.
fn known(tree: &Tree, id: Id) -> io::Result<(u64, u64)> {
    let folder = tree.folder(id).ok_or(io::ErrorKind::NotADirectory)?;
    Ok((folder.device, folder.inode))
}

fn open(tree: &Tree, parent: &File, id: Id) -> io::Result<File> {
    let folder = entry(tree, parent, id).open_directory()?;
    bu_walk::verify_directory(&folder, known(tree, id)?)?;
    Ok(folder)
}

/// The folder of an item, from the one that was scanned down.
pub fn open_folder(tree: &Tree, top: &File, id: Id) -> io::Result<File> {
    let mut line: Vec<Id> = std::iter::successors(Some(id), |&id| tree.parent(id)).collect();
    let root = line.pop().ok_or(io::ErrorKind::NotFound)?;
    let mut folder = top.try_clone()?;
    bu_walk::verify_directory(&folder, known(tree, root)?)?;
    for id in line.into_iter().rev() {
        folder = open(tree, &folder, id)?;
    }
    Ok(folder)
}

/// Delete an item with all that the scan found in it. `top` is the folder that was scanned, which
/// itself is never deleted. The totals of the tree are the caller's to count.
pub fn remove(tree: &mut Tree, top: &File, id: Id, keeper: &mut dyn Keeper) -> Result<(), Stop> {
    let mut remover = Remover {
        tree,
        keeper,
        quiet: false,
    };
    let Some(parent) = remover.tree.parent(id) else {
        return Ok(());
    };
    let folder = match open_folder(remover.tree, top, parent) {
        Ok(folder) => folder,
        Err(e) => return remover.failed(id, &e),
    };
    let mut levels = vec![Level {
        id: parent,
        folder: Some(folder),
        before: remover.tree.before(id),
    }];
    remover.start(&mut levels, id)?;
    while levels.len() > 1 {
        let at = levels.len() - 1;
        let level = &levels[at];
        if let Some(child) = remover.tree.child_after(level.id, level.before) {
            remover.start(&mut levels, child)?;
            continue;
        }
        let Some(done) = levels.pop() else { break };
        let above = &mut levels[at - 1];
        if above.folder.is_none() {
            let id = known(remover.tree, above.id);
            let found = match (&done.folder, id) {
                (Some(folder), Ok(id)) => above_of(folder, id),
                (_, Err(e)) => Err(e),
                (None, _) => Err(io::ErrorKind::NotFound.into()),
            };
            above.folder = match found {
                Ok(folder) => Some(folder),
                Err(e) => {
                    // Without it, nothing above can be deleted either.
                    remover.failed(done.id, &e)?;
                    return Ok(());
                }
            };
        }
        // What the folder held open must not keep it.
        drop(done.folder);
        if done.before.is_some() {
            // Something in it stays, and why was said already.
            remover.keep(&mut levels, done.id);
            continue;
        }
        remover.end(&mut levels, done.id, true)?;
    }
    Ok(())
}

impl Remover<'_> {
    fn failed(&mut self, id: Id, error: &io::Error) -> Result<(), Stop> {
        if self.quiet {
            return Ok(());
        }
        match self.keeper.failed(self.tree, id, error)? {
            Answer::Abort => return Err(Stop::Quit),
            Answer::Ignore => (),
            Answer::IgnoreAll => self.quiet = true,
        }
        Ok(())
    }

    /// Delete a file, or go into a folder.
    fn start(&mut self, levels: &mut Vec<Level>, id: Id) -> Result<(), Stop> {
        self.keeper.step(self.tree, id)?;
        let flags = self.tree.flags(id);
        // Nobody has looked into the ones that were left out, so they go only if they are empty.
        let is_unknown = flags & (EXCLUDED | OTHER_SYSTEM | KERNEL_SYSTEM) != 0;
        if flags & DIRECTORY == 0 || is_unknown {
            return self.end(levels, id, flags & DIRECTORY != 0);
        }
        let parent = levels.last().and_then(|l| l.folder.as_ref());
        let opened = parent.ok_or(io::ErrorKind::NotFound.into());
        match opened.and_then(|parent| open(self.tree, parent, id)) {
            Ok(folder) => {
                levels.push(Level {
                    id,
                    folder: Some(folder),
                    before: None,
                });
                // The first one stays open: it is the way to all the others.
                if let Some(far) = levels.len().checked_sub(OPEN + 1).filter(|&far| far > 0) {
                    levels[far].folder = None;
                }
                Ok(())
            }
            Err(e) => {
                self.keep(levels, id);
                self.failed(id, &e)
            }
        }
    }

    fn keep(&self, levels: &mut [Level], id: Id) {
        if let Some(level) = levels.last_mut() {
            level.before = Some(id);
        }
    }

    /// Delete a file, or a folder that is empty by now.
    fn end(&mut self, levels: &mut [Level], id: Id, is_folder: bool) -> Result<(), Stop> {
        let Some(level) = levels.last_mut() else {
            return Ok(());
        };
        let removed = match &level.folder {
            Some(parent) => entry(self.tree, parent, id).remove(is_folder),
            None => Err(io::ErrorKind::NotFound.into()),
        };
        match removed {
            Ok(()) => {
                self.tree.remove(id, level.before);
                Ok(())
            }
            Err(e) => {
                level.before = Some(id);
                self.failed(id, &e)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        scan::{scan, Options, Top},
        tree::Builder,
        watch::Quiet,
    };
    use std::{fs, os::unix::fs::symlink, path::PathBuf};

    /// Says what failed, and does something when it is an item's turn.
    struct Test<F: FnMut(&str)> {
        at: F,
        answer: Answer,
        failed: Vec<String>,
    }
    impl<F: FnMut(&str)> Keeper for Test<F> {
        fn step(&mut self, tree: &mut Tree, id: Id) -> Result<(), Stop> {
            (self.at)(std::str::from_utf8(tree.name(id)).unwrap());
            Ok(())
        }
        fn failed(&mut self, tree: &mut Tree, id: Id, _: &io::Error) -> Result<Answer, Stop> {
            self.failed
                .push(String::from_utf8(tree.name(id).to_vec()).unwrap());
            Ok(self.answer)
        }
    }

    /// outside/precious, and in top: a/one, a/two/three, a/two/zoo, and b
    struct Place(PathBuf);
    impl Place {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!("ncdu-{name}-{}", std::process::id()));
            fs::create_dir_all(root.join("top/a/two")).unwrap();
            fs::create_dir(root.join("outside")).unwrap();
            for file in [
                "outside/three",
                "top/a/one",
                "top/a/two/three",
                "top/a/two/zoo",
                "top/b",
            ] {
                fs::write(root.join(file), file).unwrap();
            }
            Self(root)
        }
        fn has(&self, path: &str) -> bool {
            self.0.join(path).symlink_metadata().is_ok()
        }
        fn read(&self) -> (Tree, Top) {
            let mut tree = Tree::new(false);
            let top = Top::open(&self.0.join("top")).unwrap();
            let mut sink = Builder::new(&mut tree);
            let folder = top.folder.try_clone().unwrap();
            scan(
                folder,
                b"/top",
                None,
                &Options::default(),
                &mut sink,
                &mut Quiet,
            )
            .unwrap();
            tree.root = sink.top;
            tree.count();
            (tree, top)
        }
        /// Delete a, or what is in it.
        fn delete(&self, name: &str, answer: Answer, at: impl FnMut(&str)) -> (Tree, Vec<String>) {
            let (mut tree, top) = self.read();
            let mut left = vec![tree.root.unwrap()];
            let id = loop {
                let id = left.pop().unwrap();
                if tree.name(id) == name.as_bytes() {
                    break id;
                }
                left.extend(tree.children(id));
            };
            let mut keeper = Test {
                at,
                answer,
                failed: Vec::new(),
            };
            let _ = remove(&mut tree, &top.folder, id, &mut keeper);
            tree.count();
            (tree, keeper.failed)
        }
    }
    impl Drop for Place {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_folder_goes_with_all_that_was_found_in_it() {
        let place = Place::new("all");
        symlink(place.0.join("outside"), place.0.join("top/a/link")).unwrap();
        let (tree, failed) = place.delete("a", Answer::Abort, |_| ());
        assert!(failed.is_empty());
        assert!(!place.has("top/a") && place.has("top/b") && place.has("outside/three"));
        assert_eq!(tree.items(tree.root.unwrap()), 1);
    }

    #[test]
    fn a_link_in_the_place_of_a_folder_is_not_followed() {
        // Before the folder is opened, and while it is worked on.
        for turn in ["a", "two", "three", "zoo"] {
            let place = Place::new(&format!("link-{turn}"));
            let (two, away) = (place.0.join("top/a/two"), place.0.join("away"));
            let mut swapped = false;
            let (tree, failed) = place.delete("a", Answer::Ignore, |name| {
                if name == turn && !std::mem::replace(&mut swapped, true) {
                    fs::rename(&two, &away).unwrap();
                    symlink("../../outside", &two).unwrap();
                }
            });
            assert!(place.has("outside/three"), "{turn}");
            assert!(place.has("top/a/two") && place.has("top/b"), "{turn}");
            assert_eq!(failed, ["two"], "{turn}");
            // It says what is left, and not what was there once.
            assert!(tree.items(tree.root.unwrap()) >= 3, "{turn}");
        }
    }

    #[test]
    fn another_folder_with_the_same_name_stays() {
        let place = Place::new("other");
        let (two, away) = (place.0.join("top/a/two"), place.0.join("away"));
        let (_, failed) = place.delete("a", Answer::Ignore, |name| {
            if name == "two" {
                fs::rename(&two, &away).unwrap();
                fs::create_dir(&two).unwrap();
                fs::write(two.join("three"), "new").unwrap();
            }
        });
        assert_eq!(failed, ["two"]);
        assert!(place.has("top/a/two/three") && place.has("away/three"));
    }

    #[test]
    fn what_came_later_stays() {
        let place = Place::new("later");
        fs::write(place.0.join("top/b"), "").unwrap();
        let new = place.0.join("top/a/two/new");
        let (tree, failed) = place.delete("a", Answer::Ignore, |name| {
            if name == "two" {
                fs::write(&new, "").unwrap();
            }
        });
        assert_eq!(failed, ["two"]);
        assert!(place.has("top/a/two/new") && !place.has("top/a/two/three"));
        assert_eq!(tree.items(tree.root.unwrap()), 3);
    }

    #[test]
    fn the_end_comes_at_the_first_error_or_after_all_of_them() {
        for (answer, count) in [
            (Answer::Abort, 1),
            (Answer::Ignore, 1),
            (Answer::IgnoreAll, 1),
        ] {
            let place = Place::new(&format!("errors-{answer:?}"));
            let gone = place.0.join("top/a/two/three");
            let (_, failed) = place.delete("a", answer, |name| {
                if name == "two" {
                    // An unlink cannot remove a folder.
                    fs::remove_file(&gone).unwrap();
                    fs::create_dir(&gone).unwrap();
                }
            });
            assert_eq!(failed.len(), count, "{answer:?}");
            assert_eq!(failed[0], "three");
            assert!(place.has("top/a/two/three"));
        }
    }

    #[test]
    fn deeper_than_folders_can_be_open() {
        let place = Place::new("deep");
        let mut at = File::open(place.0.join("top/a/two")).unwrap();
        for _ in 0..OPEN * 2 + 10 {
            let next = |name| Entry {
                parent: Some(&at),
                name: Path::new(name),
            };
            next("down").create_directory(0o700).unwrap();
            next("z").create_new(0o600).unwrap();
            let below = next("down").open_directory().unwrap();
            at = below;
        }
        let (tree, failed) = place.delete("a", Answer::Abort, |_| ());
        assert_eq!(failed, [""; 0]);
        assert!(!place.has("top/a"));
        assert_eq!(tree.items(tree.root.unwrap()), 1);
    }
}
