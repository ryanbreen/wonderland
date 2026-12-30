//! Deletes what a line of the list shows, where the list shows it, and nothing else. It goes by
//! what the scan found, not by what is on the disk now: the path is walked again from the top,
//! each folder on the way is opened in the one above it, without following a link, and has to be
//! the very folder that was scanned. A file that came later is not deleted, and neither is what
//! was left out of the scan. Their folder stays with them.
use crate::{
    item::{DIRECTORY, EXCLUDED, KERNEL_SYSTEM, OTHER_SYSTEM},
    scan::{above_of, verify, Top, OPEN},
    tree::{Id, Tree},
    watch::Stop,
};
use bu_sys::Entry;
use std::{
    ffi::OsStr,
    fs::File,
    io,
    os::unix::ffi::OsStrExt,
    path::Path,
    time::{Duration, Instant},
};

/// Others can move folders while a removal goes on, or while it waits for an answer. So the path
/// is walked again after this time.
const LOOK_AGAIN: Duration = Duration::from_millis(50);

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
    top: &'a Top,
    keeper: &'a mut dyn Keeper,
    quiet: bool,
    /// What the line shows.
    item: Id,
    /// When the path was walked last. None after a question.
    looked: Option<Instant>,
}

pub fn entry<'a>(tree: &'a Tree, parent: &'a File, id: Id) -> Entry<'a> {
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
    verify(&folder, known(tree, id)?)?;
    Ok(folder)
}

/// A folder of the list, from the path of the top down.
pub fn open_folder(tree: &Tree, top: &Top, id: Id) -> io::Result<File> {
    let mut line: Vec<Id> = std::iter::successors(Some(id), |&id| tree.parent(id)).collect();
    let root = line.pop().ok_or(io::ErrorKind::NotFound)?;
    let mut folder = top.again()?;
    verify(&folder, known(tree, root)?)?;
    for id in line.into_iter().rev() {
        folder = open(tree, &folder, id)?;
    }
    Ok(folder)
}

/// Delete an item with all that the scan found in it. `top` is the folder that was scanned, which
/// itself is never deleted. The totals of the tree are the caller's to count.
pub fn remove(tree: &mut Tree, top: &Top, id: Id, keeper: &mut dyn Keeper) -> Result<(), Stop> {
    let mut remover = Remover {
        tree,
        top,
        keeper,
        quiet: false,
        item: id,
        looked: Some(Instant::now()),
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
            match found {
                Ok(folder) => above.folder = Some(folder),
                Err(e) => {
                    remover.go_back(&mut levels, &e)?;
                    continue;
                }
            }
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
        self.looked = None;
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
        let is_left_out = flags & (EXCLUDED | OTHER_SYSTEM | KERNEL_SYSTEM) != 0;
        if is_left_out && id != self.item {
            self.keep(levels, id);
            return self.failed(id, &io::Error::other("it was left out of the scan"));
        }
        // Nobody has looked into one that was left out, so it goes only if it is empty.
        if flags & DIRECTORY == 0 || is_left_out {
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

    /// The folder that is worked on is not where the list shows it any more. Go back to the last
    /// one that still is. Without one, there is no level left, and nothing more to do.
    fn go_back(&mut self, levels: &mut Vec<Level>, error: &io::Error) -> Result<(), Stop> {
        while let Some(moved) = levels.pop() {
            let Some(above) = levels.last_mut() else {
                break;
            };
            if let Ok(folder) = open_folder(self.tree, self.top, above.id) {
                (above.folder, above.before) = (Some(folder), Some(moved.id));
                return self.failed(moved.id, error);
            }
        }
        self.failed(self.item, error)
    }

    /// Delete a file, or a folder that is empty by now.
    fn end(&mut self, levels: &mut Vec<Level>, id: Id, is_folder: bool) -> Result<(), Stop> {
        let Some(level) = levels.last_mut() else {
            return Ok(());
        };
        if self.looked.is_none_or(|at| at.elapsed() >= LOOK_AGAIN) {
            if let Err(e) = open_folder(self.tree, self.top, level.id) {
                return self.go_back(levels, &e);
            }
            self.looked = Some(Instant::now());
        }
        let removed = match &level.folder {
            Some(parent) => {
                let at = entry(self.tree, parent, id);
                at.remove(is_folder).map_err(|e| {
                    // Systems name this in different ways, and some of them badly.
                    let is_other = !is_folder && at.status().is_ok_and(|s| s.is_dir());
                    if is_other {
                        io::ErrorKind::IsADirectory.into()
                    } else {
                        e
                    }
                })
            }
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
        scan::{scan, Options, Pattern, Top},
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
        fn read(&self, options: &Options) -> (Tree, Top) {
            let mut tree = Tree::new(false);
            let top = Top::open(&self.0.join("top")).unwrap();
            let mut sink = Builder::new(&mut tree);
            scan(&top, options, &mut sink, &mut Quiet).unwrap();
            tree.root = sink.top;
            tree.count();
            (tree, top)
        }
        /// Delete a, or what is in it.
        fn delete(&self, name: &str, answer: Answer, at: impl FnMut(&str)) -> (Tree, Vec<String>) {
            self.delete_from(self.read(&Options::default()), name, answer, at)
        }
        fn delete_from(
            &self,
            (mut tree, top): (Tree, Top),
            name: &str,
            answer: Answer,
            at: impl FnMut(&str),
        ) -> (Tree, Vec<String>) {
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
            let _ = remove(&mut tree, &top, id, &mut keeper);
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
    fn what_has_moved_stays_where_it_is() {
        // Before the removal: the top, with another folder in its place or with none.
        for is_new in [false, true] {
            let place = Place::new(&format!("moved-{is_new}"));
            let read = place.read(&Options::default());
            fs::rename(place.0.join("top"), place.0.join("archive")).unwrap();
            if is_new {
                fs::create_dir_all(place.0.join("top/a")).unwrap();
                fs::write(place.0.join("top/a/one"), "new").unwrap();
            }
            let (_, failed) = place.delete_from(read, "a", Answer::Ignore, |_| ());
            assert_eq!(failed, ["a"]);
            assert!(place.has("archive/a/two/three") && place.has("archive/a/one"));
            assert_eq!(place.has("top/a/one"), is_new);
        }
        // In the middle of it: the top, the folder itself, and one below.
        for (from, to, reason) in [
            ("top", "archive", "a"),
            ("top/a", "archive", "a"),
            ("top/a/two", "archive", "two"),
        ] {
            let place = Place::new(&format!("moves-{reason}-{}", from.len()));
            let mut moved = false;
            let (_, failed) = place.delete("a", Answer::Ignore, |name| {
                if ["three", "zoo"].contains(&name) && !std::mem::replace(&mut moved, true) {
                    fs::rename(place.0.join(from), place.0.join(to)).unwrap();
                    std::thread::sleep(LOOK_AGAIN);
                }
            });
            assert_eq!(failed, [reason], "{from}");
            let two = ["archive/a/two", "archive/two", "archive"][from.matches('/').count()];
            for file in ["three", "zoo"] {
                assert!(place.has(&format!("{two}/{file}")), "{from} {file}");
            }
            // The rest of a goes, as far as it is where it was.
            if from == "top/a/two" {
                assert!(!place.has("top/a/one"));
            }
        }
    }

    #[test]
    fn what_was_left_out_stays_with_its_folder() {
        let place = Place::new("out");
        for folder in ["build", "cache"] {
            fs::create_dir(place.0.join("top/a").join(folder)).unwrap();
        }
        let tag = "Signature: 8a477f597d28d172789f06886806bc55\n";
        fs::write(place.0.join("top/a/cache/CACHEDIR.TAG"), tag).unwrap();
        let options = Options {
            patterns: ["zoo", "build"]
                .map(|text| Pattern::new(text.as_bytes()))
                .into(),
            exclude_caches: true,
            ..Options::default()
        };
        // The empty folder is a folder, and does not go as a file would.
        let read = place.read(&options);
        let (_, failed) = place.delete_from(read, "build", Answer::Ignore, |_| ());
        assert_eq!(failed, ["build"]);
        let read = place.read(&options);
        let (_, mut failed) = place.delete_from(read, "a", Answer::Ignore, |_| ());
        failed.sort();
        assert_eq!(failed, ["build", "cache", "zoo"]);
        for left in ["build", "cache/CACHEDIR.TAG", "two/zoo"] {
            assert!(place.has(&format!("top/a/{left}")), "{left}");
        }
        assert!(!place.has("top/a/one") && !place.has("top/a/two/three"));
        // The file itself goes when it is the one that the line shows.
        let read = place.read(&options);
        let (_, failed) = place.delete_from(read, "zoo", Answer::Ignore, |_| ());
        assert!(failed.is_empty() && !place.has("top/a/two/zoo"));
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
