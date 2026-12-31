//! Files below a folder in which somebody else may write: a container, an image, or a system that is
//! given by its root. Links lead where they lead after a chroot(2) to that folder. Each step goes from
//! one open folder to the next, so what is put in the way meanwhile leads nowhere else either.
use crate::{
    directory_names,
    errno::{EISDIR, ELOOP},
    os_str, Entry, Status,
};
use std::{
    ffi::OsString,
    fs::File,
    io::{self, Read},
    path::{Component, Path, PathBuf},
    rc::Rc,
};

/// The most links that lead from one to the next.
const HOPS: usize = 40;
/// The longest target of a link.
const PATH: usize = 4096;

#[derive(Debug)]
pub struct Below(File);

impl Below {
    /// The folder itself is one that the caller names, and may be a link.
    pub fn new(top: &Path) -> io::Result<Self> {
        let top = Entry {
            parent: None,
            name: top,
        };
        top.pin_directory().map(Self)
    }

    /// The folder that a path ends in, and the name there, which is no link if `last`. There is no
    /// name where the path ends with the folder. With `make`, folders that are missing are made.
    fn walk(&self, path: &Path, last: bool, make: bool) -> io::Result<(File, Option<OsString>)> {
        let parts = |path: &Path| -> Vec<OsString> {
            let parts = path.components().rev();
            parts.map(|part| part.as_os_str().to_owned()).collect()
        };
        let mut rest = parts(path);
        let mut inside: Vec<File> = Vec::new();
        let mut hops = 0;
        while let Some(part) = rest.pop() {
            match Path::new(&part).components().next() {
                Some(Component::RootDir) => inside.clear(),
                Some(Component::ParentDir) => drop(inside.pop()),
                Some(Component::Normal(_)) => {
                    let here = inside.last().unwrap_or(&self.0);
                    let at = Entry {
                        parent: Some(here),
                        name: Path::new(&part),
                    };
                    let end = rest.is_empty();
                    if !end || last {
                        if let Ok(to) = at.read_link(PATH) {
                            hops += 1;
                            if hops > HOPS || to.len() == PATH {
                                return Err(io::Error::from_raw_os_error(ELOOP));
                            }
                            rest.extend(parts(Path::new(os_str(&to))));
                            continue;
                        }
                    }
                    if end {
                        return Ok((here.try_clone()?, Some(part)));
                    }
                    let next = match at.pin_directory_nofollow() {
                        Err(e) if make && e.kind() == io::ErrorKind::NotFound => {
                            match at.create_directory(0o777) {
                                Err(e) if e.kind() != io::ErrorKind::AlreadyExists => Err(e),
                                _ => at.pin_directory_nofollow(),
                            }
                        }
                        next => next,
                    };
                    inside.push(next?);
                }
                _ => {}
            }
        }
        Ok((inside.pop().map_or_else(|| self.0.try_clone(), Ok)?, None))
    }

    /// The open folder in which an entry is, and its name there, for a change. A last link is not
    /// followed. With `make`, folders that are missing are made.
    pub fn spot(&self, path: &Path, make: bool) -> io::Result<(File, OsString)> {
        let (dir, name) = self.walk(path, false, make)?;
        Ok((dir, name.ok_or(io::ErrorKind::InvalidInput)?))
    }

    /// A folder, open so that its names can be read.
    pub fn folder(&self, path: &Path) -> io::Result<File> {
        let (dir, name) = self.walk(path, true, false)?;
        let name = name.unwrap_or_else(|| ".".into());
        let at = Entry {
            parent: Some(&dir),
            name: Path::new(&name),
        };
        at.open_read(false, true)
    }

    pub fn names(&self, path: &Path) -> io::Result<Vec<OsString>> {
        directory_names(&self.folder(path)?)
    }

    /// What stands there, where a last link is a link.
    pub fn status(&self, path: &Path) -> io::Result<Status> {
        let (dir, name) = self.spot(path, false)?;
        let at = Entry {
            parent: Some(&dir),
            name: Path::new(&name),
        };
        at.status()
    }

    /// A regular file, and nothing that somebody could have this wait for.
    pub fn file(&self, path: &Path) -> io::Result<File> {
        let (dir, name) = self.walk(path, true, false)?;
        let name = name.ok_or(io::ErrorKind::IsADirectory)?;
        let at = Entry {
            parent: Some(&dir),
            name: Path::new(&name),
        };
        open_regular(&at)
    }

    /// What a regular file has, if that is no more than `most` bytes.
    pub fn read(&self, path: &Path, most: u64) -> io::Result<Vec<u8>> {
        read_regular(self.file(path)?, most)
    }

    /// Gives an entry another name. An entry that has it goes, and never what a link leads to.
    pub fn rename(&self, old: &Path, new: &Path) -> io::Result<()> {
        let ((from, old), (to, new)) = (self.spot(old, false)?, self.spot(new, false)?);
        let old = Entry {
            parent: Some(&from),
            name: Path::new(&old),
        };
        old.rename(&Entry {
            parent: Some(&to),
            name: Path::new(&new),
        })
    }

    /// Removes an entry of a folder, and never what a link leads to.
    pub fn remove(&self, path: &Path, directory: bool) -> io::Result<()> {
        let (dir, name) = self.spot(path, false)?;
        let at = Entry {
            parent: Some(&dir),
            name: Path::new(&name),
        };
        at.remove(directory)
    }
}

/// A folder somewhere below another one, with the path that it has for people. What is asked for here
/// is named by such a path too.
#[derive(Clone, Debug)]
pub struct Folder {
    top: Rc<Below>,
    inside: PathBuf,
    pub path: PathBuf,
}

impl Folder {
    /// The folder `inside` below `top`. It need not be there.
    pub fn new(top: &Path, inside: &Path) -> io::Result<Self> {
        let inside = inside.strip_prefix("/").unwrap_or(inside);
        let whole = inside.as_os_str().is_empty();
        Ok(Self {
            top: Rc::new(Below::new(top)?),
            inside: inside.into(),
            path: if whole { top.into() } else { top.join(inside) },
        })
    }
    /// A folder that the caller names himself, so that the links in it lead where they do for all.
    pub fn named(path: &Path) -> io::Result<Self> {
        Below::new(path)?;
        Ok(Self {
            top: Rc::new(Below::new(Path::new("/"))?),
            inside: std::path::absolute(path)?,
            path: path.into(),
        })
    }
    /// One in it.
    pub fn join(&self, name: impl AsRef<Path>) -> Self {
        Self {
            top: Rc::clone(&self.top),
            inside: self.inside.join(&name),
            path: self.path.join(&name),
        }
    }
    fn at(&self, path: &Path) -> io::Result<PathBuf> {
        let rest = path.strip_prefix(&self.path);
        let rest = rest.map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
        Ok(self.inside.join(rest))
    }
    pub fn names(&self, path: &Path) -> io::Result<Vec<OsString>> {
        self.top.names(&self.at(path)?)
    }
    pub fn folder(&self, path: &Path) -> io::Result<File> {
        self.top.folder(&self.at(path)?)
    }
    pub fn file(&self, path: &Path) -> io::Result<File> {
        self.top.file(&self.at(path)?)
    }
    pub fn status(&self, path: &Path) -> io::Result<Status> {
        self.top.status(&self.at(path)?)
    }
    pub fn rename(&self, old: &Path, new: &Path) -> io::Result<()> {
        self.top.rename(&self.at(old)?, &self.at(new)?)
    }
    pub fn remove(&self, path: &Path) -> io::Result<()> {
        self.top.remove(&self.at(path)?, false)
    }
}

/// Opens an entry for reading if it is a regular file. This does not follow a link, and never waits.
pub fn open_regular(at: &Entry<'_>) -> io::Result<File> {
    let wrong = || io::Error::new(io::ErrorKind::InvalidInput, "not a regular file");
    // Opening is enough for some devices to do something.
    let data = at.status()?;
    if data.is_dir() {
        return Err(io::Error::from_raw_os_error(EISDIR));
    }
    if !data.is_file() {
        return Err(wrong());
    }
    let file = at.open_read(false, false)?;
    if !file.metadata()?.is_file() {
        return Err(wrong());
    }
    Ok(file)
}

/// All of an open file, if that is no more than `most` bytes.
pub fn read_regular(file: File, most: u64) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    file.take(most + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > most {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    Ok(bytes)
}

#[test]
fn links_lead_below_the_folder() {
    use std::{fs, os::unix::fs::symlink};
    let top = std::env::temp_dir().join(format!("bu-sys-below-{}", std::process::id()));
    fs::create_dir_all(top.join("root/usr/lib")).unwrap();
    fs::write(top.join("secret"), "outside").unwrap();
    let root = top.join("root");
    fs::write(root.join("usr/lib/name"), "inside").unwrap();
    symlink("usr/lib", root.join("lib")).unwrap();
    symlink("/lib/../lib/name", root.join("name")).unwrap();
    symlink("../secret", root.join("out")).unwrap();
    symlink(&top, root.join("away")).unwrap();
    symlink("round", root.join("round")).unwrap();
    let below = Below::new(&root).unwrap();
    let read = |path: &str| below.read(Path::new(path), 6).map_err(|e| e.kind());
    assert_eq!(read("/lib/name").unwrap(), b"inside");
    assert_eq!(read("name").unwrap(), b"inside");
    assert_eq!(read("../../lib/name").unwrap(), b"inside");
    for path in ["out", "away/secret"] {
        assert_eq!(read(path), Err(io::ErrorKind::NotFound), "{path}");
    }
    assert!(read("round").is_err() && read("lib").is_err());
    assert!(below.read(Path::new("name"), 5).is_err());
    // In a folder that somebody names, they lead out of it.
    let named = Folder::named(&root).unwrap();
    let file = named.file(&root.join("out")).unwrap();
    assert_eq!(read_regular(file, 7).unwrap(), b"outside");
    assert!(named
        .names(&root.join("away"))
        .unwrap()
        .contains(&"secret".into()));
    assert!(Folder::named(&root.join("none")).is_err());
    // The link goes, and not what it leads to.
    below.remove(Path::new("name"), false).unwrap();
    assert_eq!(read("/lib/name").unwrap(), b"inside");
    let (dir, name) = below.spot(Path::new("a/b/c"), true).unwrap();
    assert!(dir.metadata().unwrap().is_dir() && name == "c" && root.join("a/b").is_dir());
    fs::remove_dir_all(top).unwrap();
}
