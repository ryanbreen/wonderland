//! Whether two names are one entry of a folder. A disk can take `Case` and `case`, or the two ways
//! to write an accent, for one name, and only the disk knows which ones. So it is asked, and no
//! letters are compared here. Two hard links are two entries, however alike their names are.
use super::*;

pub(crate) type Entry = (Id, OsString);

/// The folder of a path and the name in it, as the path has it.
pub(crate) fn entry(path: &Path) -> io::Result<Entry> {
    let name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    Ok((id(&fs::metadata(tree::parent(path))?), name.to_owned()))
}

/// Whether two paths are one entry of a folder. If nothing can tell, they are.
pub fn same_entry(a: &Path, b: &Path) -> bool {
    let (Ok(x), Ok(y)) = (entry(a), entry(b)) else {
        return false;
    };
    x.0 == y.0 && Folder::of(a).same(&x.1, &y.1)
}

/// Whether `to` is the entry `from`, and only written in another way than the folder has it.
pub fn respelled(from: &Path, to: &Path) -> bool {
    let name = to.file_name();
    from.file_name() != name
        && same_entry(from, to)
        && Folder::of(to)
            .listed()
            .is_ok_and(|listed| name.is_some_and(|name| !listed.contains_key(name)))
}

/// The open folder, or else that of a path.
#[derive(Clone, Copy)]
pub(crate) struct Folder<'a> {
    pub open: Option<&'a File>,
    /// A path in it.
    pub path: &'a Path,
}
impl<'a> Folder<'a> {
    pub fn of(path: &'a Path) -> Self {
        Self { open: None, path }
    }
    fn status(&self, name: &OsStr) -> Option<Status> {
        let path = self.path.with_file_name(name);
        backup::place(self.open, &path).status().ok()
    }
    /// The names in it, each with the number of its file.
    fn listed(&self) -> io::Result<HashMap<OsString, u64>> {
        let dir = match self.open {
            // It may be a handle that cannot be read.
            Some(_) => Place {
                parent: self.open,
                name: Path::new("."),
            },
            None => whole(tree::parent(self.path)),
        };
        let mut names = HashMap::new();
        bu_sys::visit_names(&dir.open_component(true)?, |name, _, number| {
            names.insert(name.to_owned(), number);
            Ok(true)
        })?;
        Ok(names)
    }

    pub fn same(&self, a: &OsStr, b: &OsStr) -> bool {
        if a == b {
            return true;
        }
        let (Some(x), Some(y)) = (self.status(a), self.status(b)) else {
            return false;
        };
        if id_of(&x) != id_of(&y) {
            return false;
        }
        if x.is_dir() || x.st_nlink == 1 {
            return true;
        }
        // These are two links of one file, or two ways to write one of them.
        let listed = self.listed().unwrap_or_default();
        if listed.contains_key(a) && listed.contains_key(b) {
            return false;
        }
        match (self.find(a, &x, &listed), self.find(b, &y, &listed)) {
            (Some(a), Some(b)) => a == b,
            _ => true,
        }
    }

    /// The name that the folder itself has for an entry.
    pub fn stored(&self, name: &OsStr) -> Option<OsString> {
        self.find(name, &self.status(name)?, &self.listed().ok()?)
    }
    fn find(
        &self,
        name: &OsStr,
        status: &Status,
        listed: &HashMap<OsString, u64>,
    ) -> Option<OsString> {
        if listed.contains_key(name) {
            return Some(name.to_owned());
        }
        #[cfg(target_os = "macos")]
        if let Ok(stored) = backup::place(self.open, &self.path.with_file_name(name)).stored_name()
        {
            return Some(stored);
        }
        let is = |other: &&OsString| {
            let there = self.status(other);
            there.is_some_and(|there| id_of(&there) == id_of(status))
        };
        let numbered = listed.iter().filter(|(_, number)| **number == status.st_ino);
        let mut links: Vec<_> = numbered.map(|(other, _)| other).filter(is).collect();
        if links.is_empty() {
            // Not every file system has the same numbers in its folders.
            links = listed.keys().filter(is).collect();
        }
        match links[..] {
            [only] => Some(only.clone()),
            _ => links.into_iter().find(|link| self.is_one(link, name)).cloned(),
        }
    }

    /// Whether the kernel has one entry for both. While it is open, its name does not change with
    /// the way that leads to it.
    #[cfg(target_os = "linux")]
    fn is_one(&self, a: &OsStr, b: &OsStr) -> bool {
        use std::os::fd::AsRawFd;
        let hold = |name: &OsStr| {
            let path = self.path.with_file_name(name);
            backup::place(self.open, &path).pin(false, false)
        };
        let (Ok(a), Ok(b)) = (hold(a), hold(b)) else {
            return false;
        };
        let name = |file: &File| fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd()));
        matches!((name(&a), name(&b)), (Ok(a), Ok(b)) if a == b)
    }
    #[cfg(not(target_os = "linux"))]
    fn is_one(&self, _: &OsStr, _: &OsStr) -> bool {
        false
    }
}

/// Entries that a command has made, in any folder.
#[derive(Default)]
pub struct Entries {
    names: HashSet<Entry>,
    files: HashMap<Id, Vec<Entry>>,
}
impl Entries {
    pub(crate) fn insert(&mut self, entry: Entry, file: Id) {
        if self.names.insert(entry.clone()) || !self.files.contains_key(&file) {
            self.files.entry(file).or_default().push(entry);
        }
    }
    /// Whether `entry` of `folder`, which leads to `file`, is one of them in any spelling.
    pub(crate) fn has(&self, folder: Folder, entry: &Entry, file: Id) -> bool {
        let alike = |(dir, name): &Entry| *dir == entry.0 && folder.same(name, &entry.1);
        self.names.contains(entry) || self.files.get(&file).is_some_and(|all| all.iter().any(alike))
    }
    /// Add what is at `path`, a name of `file`.
    pub fn add(&mut self, path: &Path, file: &Metadata) {
        if let Ok(entry) = entry(path) {
            self.insert(entry, id(file))
        }
    }
    /// Whether `path`, a name of `file`, is one of them.
    pub fn holds(&self, path: &Path, file: &Metadata) -> bool {
        entry(path).is_ok_and(|entry| self.has(Folder::of(path), &entry, id(file)))
    }
}

/// What the copy of a tree has put into one folder. Two names of the source can be one there. On a
/// disk that tells them apart, that costs no call for a folder that is new or whose files are all
/// replaced, and for another one it costs a listing.
#[derive(Default)]
pub(crate) struct Filled {
    /// The new files, until something asks for their numbers.
    fresh: Vec<OsString>,
    /// How many of them were looked at one by one.
    looked: usize,
    files: HashMap<Id, Vec<OsString>>,
    /// The numbers of the files that were there when the folder was listed.
    listed: Option<HashSet<u64>>,
}
impl Filled {
    /// `name` is a new file. It can have taken the place of `old`.
    pub fn made(&mut self, name: &OsStr, old: Option<Id>) {
        if let (Some(listed), Some((_, number))) = (&mut self.listed, old) {
            // Another file can get that number.
            listed.remove(&number);
        }
        self.fresh.push(name.to_owned())
    }
    /// The copy went into the file or the folder that had the name.
    pub fn used(&mut self, name: &OsStr, file: Id) {
        self.files.entry(file).or_default().push(name.to_owned())
    }
    /// Whether `name`, which leads to `file`, is what the copy of another name has made or used.
    pub fn has(&mut self, folder: Folder, name: &OsStr, file: Id) -> bool {
        const FEW: usize = 4;
        if self.listed.is_none() && self.looked + self.fresh.len() > FEW {
            let mut numbers = HashSet::new();
            let listed = folder.listed().unwrap_or_default();
            if listed.values().any(|number| *number == file.1) {
                let files = &mut self.files;
                self.fresh.retain(|name| match listed.get(name) {
                    Some(number) => {
                        files.entry((file.0, *number)).or_default().push(name.clone());
                        false
                    }
                    None => true,
                });
                self.look(folder);
                numbers.extend(listed.into_values());
            }
            self.listed = Some(numbers);
        }
        if !self.listed.as_ref().is_some_and(|listed| listed.contains(&file.1)) {
            self.look(folder);
        }
        let other = |made: &OsString| made != name && folder.same(made, name);
        self.files.get(&file).is_some_and(|made| made.iter().any(other))
    }
    fn look(&mut self, folder: Folder) {
        self.looked += self.fresh.len();
        for name in self.fresh.drain(..) {
            if let Some(status) = folder.status(&name) {
                self.files.entry(id_of(&status)).or_default().push(name)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder with the files NAMES, and whether its disk takes two spellings for one name.
    fn folder(label: &str, names: &[&str]) -> (PathBuf, bool) {
        let dir = std::env::temp_dir().join(format!("bu-copy-{label}-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        for name in names {
            fs::write(dir.join(name), name).unwrap();
        }
        let blind = dir.with_file_name(dir.file_name().unwrap().to_ascii_uppercase()).exists();
        (dir, blind)
    }

    /// Two hard links can have names that are alike in every way but the disk's.
    #[test]
    fn a_link_is_no_spelling_of_another() {
        let (dir, blind) = folder("links", &["Café", "one"]);
        let at = |name: &str| dir.join(name);
        fs::hard_link(at("Café"), at("Noël")).unwrap();
        assert!(!same_entry(&at("Café"), &at("Noël")));
        assert!(!same_entry(&at("Café"), &at("noël")));
        assert_eq!(same_entry(&at("Noël"), &at("noël")), blind);
        assert_eq!(respelled(&at("Noël"), &at("noël")), blind);
        assert_eq!(respelled(&at("one"), &at("ONE")), blind);
        assert!(!respelled(&at("ONE"), &at("one")));
        assert!(!respelled(&at("one"), &at("two")));
        fs::remove_dir_all(dir).unwrap();
    }

    /// The names come from a folder that has both, and here they can be one file.
    #[test]
    fn a_name_of_the_same_tree_is_found_again() {
        let number = |path: &Path| id(&fs::symlink_metadata(path).unwrap());
        let many = ["a", "b", "c", "d", "e", "File", "Other"];
        for made in [&many[5..], &many] {
            let (dir, blind) = folder("filled", &["old"]);
            let here = dir.join("old");
            let mut filled = Filled::default();
            for name in made {
                assert!(!filled.has(Folder::of(&here), "old".as_ref(), number(&here)));
                fs::write(dir.join(name), "").unwrap();
                filled.made(name.as_ref(), None);
            }
            filled.used("old".as_ref(), number(&here));
            for name in ["file", "OTHER", "OLD"] {
                if blind {
                    let file = number(&dir.join(name));
                    assert!(filled.has(Folder::of(&here), name.as_ref(), file), "{name}");
                }
            }
            let file = number(&dir.join("File"));
            assert!(!filled.has(Folder::of(&here), "File".as_ref(), file));
            fs::remove_dir_all(dir).unwrap();
        }
    }
}
