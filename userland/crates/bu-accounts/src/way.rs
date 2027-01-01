//! The way from a root directory to a home. Each step is taken from an open
//! directory. So a link leads below that root, as it does for a process that has
//! it as its own, and nobody can turn a step that is done to another place.
use crate::store::io;
use crate::{Result, parse};
use bu_messages::tr;
use bu_sys::Entry;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::{File, Metadata};
use std::io::ErrorKind;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

/// The links that may follow each other, as many as on Linux.
const LINKS: u32 = 40;
const LINK_SIZE: usize = 4096;

/// A directory, whatever name leads to it: its device and its number there.
type Place = (u64, u64);
fn place(dir: &File) -> std::io::Result<Place> {
    let m = dir.metadata()?;
    Ok((m.dev(), m.ino()))
}

struct Step {
    dir: File,
    /// Its path, without a link below the root.
    path: PathBuf,
}
struct Way {
    root: Step,
    below: Vec<Step>,
    /// Every directory on the way, also those that a link led away from.
    passed: Vec<Place>,
    /// The place and the owner of what is there, if it is no directory.
    file: Option<(PathBuf, u32)>,
    /// Its path at each link on the way, before the link is followed. It starts below
    /// the root.
    names: Vec<PathBuf>,
    /// Whether only the writer (root on the live system, or the unprivileged
    /// owner of an offline prefix) can change the way. Every directory and
    /// every link on it then belongs to the writer.
    safe: bool,
}
impl Way {
    fn new(root: &Path) -> std::io::Result<Self> {
        let entry = Entry {
            parent: None,
            name: root,
        };
        let dir = entry.pin_directory()?;
        Ok(Self {
            passed: vec![place(&dir)?],
            root: Step {
                dir,
                path: root.to_owned(),
            },
            below: vec![],
            file: None,
            names: vec![],
            safe: true,
        })
    }
    fn end(&self) -> &Step {
        self.below.last().unwrap_or(&self.root)
    }
    /// A path without that of the root.
    fn inner(&self, path: &Path) -> PathBuf {
        path.strip_prefix(&self.root.path).unwrap_or(path).to_owned()
    }
    /// Whether it ends at the root directory, whatever name led there.
    fn at_root(&self) -> std::io::Result<bool> {
        Ok(place(&self.end().dir)? == self.passed[0])
    }
    /// Go on to a directory. After an error, `passed` has what is on the way to it.
    fn walk(&mut self, to: &Path) -> std::io::Result<()> {
        let writer = bu_sys::user_ids().1;
        let mut names = steps(to);
        let mut links = 0;
        while let Some(name) = names.pop() {
            if name == ".." {
                self.below.pop();
                continue;
            }
            let here = self.end();
            let entry = Entry {
                parent: Some(&here.dir),
                name: Path::new(&name),
            };
            let status = entry.status()?;
            if status.is_symlink() {
                links += 1;
                if links > LINKS {
                    return Err(std::io::Error::from_raw_os_error(bu_sys::errno::ELOOP));
                }
                let target = PathBuf::from(OsString::from_vec(entry.read_link(LINK_SIZE)?));
                let whole = [&name].into_iter().chain(names.iter().rev());
                let whole = whole.fold(self.inner(&here.path), |path, name| path.join(name));
                self.safe &= status.st_uid == writer;
                if target.is_absolute() {
                    self.below.clear();
                }
                names.extend(steps(&target));
                self.names.push(whole);
                continue;
            }
            if names.is_empty() && !status.is_dir() {
                self.file = Some((here.path.join(&name), status.st_uid));
                return Err(ErrorKind::NotADirectory.into());
            }
            let dir = entry.pin_directory_nofollow()?;
            let path = here.path.join(&name);
            let m = dir.metadata()?;
            self.safe &= m.uid() == writer && m.mode() & 0o022 == 0;
            self.passed.push((m.dev(), m.ino()));
            self.below.push(Step { dir, path });
        }
        Ok(())
    }
}
/// The names in a path, the last one first.
fn steps(path: &Path) -> Vec<OsString> {
    let name = |part| match part {
        Component::Normal(name) => Some(name.to_owned()),
        Component::ParentDir => Some("..".into()),
        _ => None,
    };
    path.components().rev().filter_map(name).collect()
}
/// Whether an error says that a path leads to nothing.
fn absent(why: &std::io::Error) -> bool {
    matches!(why.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory)
        || why.raw_os_error() == Some(bu_sys::errno::ELOOP)
}

/// The place of a home, which need not exist. The directories above it do, and
/// only the writer can change the way through them. So the path stays right.
pub fn home_path(root: &Path, home: &Path) -> Result<PathBuf> {
    // This drops the slashes that say nothing.
    let home = &home.components().collect::<PathBuf>();
    if !parse::absolute(home.as_os_str().as_encoded_bytes()) {
        return Err(tr!("invalid home").into());
    }
    let (Some(parent), Some(name)) = (home.parent(), home.file_name()) else {
        return Err(tr!("invalid home").into());
    };
    let mut way = io(Way::new(root))?;
    io(way.walk(parent))?;
    if !way.safe {
        return Err(tr!("unsafe home parent").into());
    }
    Ok(way.end().path.join(name))
}

/// A home that exists.
pub(crate) struct Home {
    /// The way to the directory that has it.
    way: Way,
    name: OsString,
    /// The owner, for a link that of what it leads to.
    pub uid: u32,
    pub is_dir: bool,
    pub is_link: bool,
}
impl Home {
    pub fn find(root: &Path, home: &Path) -> Result<Option<Self>> {
        let (Some(parent), Some(name)) = (home.parent(), home.file_name()) else {
            return Ok(None);
        };
        let find = || {
            let mut way = Way::new(root)?;
            way.walk(parent)?;
            let entry = Entry {
                parent: Some(&way.end().dir),
                name: Path::new(name),
            };
            let status = entry.status()?;
            let uid = if status.is_symlink() {
                let mut target = Way::new(root)?;
                match (target.walk(home), target.file.take()) {
                    (Err(_), Some((_, uid))) => uid,
                    (found, _) => found.and_then(|()| target.end().dir.metadata())?.uid(),
                }
            } else {
                status.st_uid
            };
            Ok(Self {
                way,
                name: name.to_owned(),
                uid,
                is_dir: status.is_dir(),
                is_link: status.is_symlink(),
            })
        };
        match find() {
            Err(why) if absent(&why) => Ok(None),
            found => io(found).map(Some),
        }
    }
    pub fn path(&self) -> PathBuf {
        self.way.end().path.join(&self.name)
    }
    pub fn open(&self) -> std::io::Result<(File, Metadata)> {
        let entry = Entry {
            parent: Some(&self.way.end().dir),
            name: Path::new(&self.name),
        };
        let dir = entry.open_directory()?;
        let m = dir.metadata()?;
        Ok((dir, m))
    }
}

/// Whether a home is the root directory, by whatever name.
pub fn is_root(root: &Path, home: &Path) -> Result<bool> {
    let mut way = io(Way::new(root))?;
    match way.walk(home) {
        Err(why) if absent(&why) => Ok(false),
        found => io(found.and_then(|()| way.at_root())),
    }
}

/// Whether a directory is at the place of a home, or at the end of its links, and
/// why none is.
pub fn reach_home(root: &Path, home: &Path) -> std::io::Result<()> {
    Way::new(root)?.walk(home)
}

/// The end of the way to a file or a directory.
fn end(root: &Path, path: &Path) -> std::io::Result<(Way, PathBuf)> {
    let mut way = Way::new(root)?;
    match (way.walk(path), way.file.take()) {
        (Err(_), Some((place, _))) => Ok((way, place)),
        (found, _) => {
            found?;
            let place = way.end().path.clone();
            Ok((way, place))
        }
    }
}
/// The place of a file or a directory of a tree, whose links lead below its root.
pub fn below(root: &Path, path: &Path) -> std::io::Result<PathBuf> {
    end(root, path).map(|(_, place)| place)
}
/// Where a path leads, and every name by which it gets there: the path itself, and what
/// it becomes with each link that it goes through. All of them start below the root.
/// Without a file at its end there is nothing.
pub fn names(root: &Path, path: &Path) -> Result<Option<(PathBuf, Vec<PathBuf>)>> {
    match end(root, path) {
        Err(why) if absent(&why) => Ok(None),
        found => {
            let (way, place) = io(found)?;
            let place = way.inner(&place);
            let itself = path.strip_prefix("/").unwrap_or(path).components().collect();
            let mut names = [itself].into_iter().chain(way.names).filter(|name| *name != place).collect::<Vec<_>>();
            names.dedup();
            Ok(Some((place, names)))
        }
    }
}

/// What is at the place of a home, or of a mailbox.
pub struct Found {
    pub place: PathBuf,
    /// The owner, for a link that of what it leads to.
    pub uid: u32,
    pub is_dir: bool,
    pub is_link: bool,
}
pub fn find_home(root: &Path, home: &Path) -> Result<Option<Found>> {
    Ok(Home::find(root, home)?.map(|found| Found {
        place: found.path(),
        uid: found.uid,
        is_dir: found.is_dir,
        is_link: found.is_link,
    }))
}

/// The home of an account, if there is one. It is a directory that belongs to
/// the account, in a place where only the writer can put another.
pub fn own_home(root: &Path, home: &Path, uid: u32) -> Result<Option<PathBuf>> {
    let Some(found) = Home::find(root, home)? else {
        return Ok(None);
    };
    if !found.is_dir || found.uid != uid {
        return Err("home is not a directory owned by the account".into());
    }
    home_path(root, home).map(Some)
}

/// Whether somebody else needs the directory of a home: it is the home of
/// another account too, or the way to one leads through it, or one is in it.
/// Names do not tell, because a link or a bind mount gives a directory another.
/// The root directory is nobody's home in that sense: every way starts there. The
/// answer is the index of one of the others. A home that nobody can tell the place
/// of is an error, because it can be in this one.
pub fn home_in_use(root: &Path, home: &Path, others: &[&Path]) -> Result<Option<usize>> {
    let mut own = io(Way::new(root))?;
    match own.walk(home) {
        Err(why) if absent(&why) => return Ok(None),
        found => io(found)?,
    }
    if io(own.at_root())? {
        return Ok(None);
    }
    let own = &own.end().dir;
    let shared = io(place(own))?;
    let mut homes = BTreeMap::new();
    for (at, home) in others.iter().enumerate() {
        let mut way = io(Way::new(root))?;
        let found = way.walk(home);
        if way.passed.contains(&shared) {
            return Ok(Some(at));
        }
        match found {
            Ok(()) => drop(homes.insert(io(place(&way.end().dir))?, at)),
            Err(why) if absent(&why) => {}
            Err(why) => {
                let (home, why) = (home.display(), bu_sys::errno::reason(&why));
                return Err(format!("cannot tell where the home {home} is: {why}"));
            }
        }
    }
    io(has_inside(own, &homes))
}
/// Which of these places is in a directory, for example by a bind mount.
fn has_inside(top: &File, places: &BTreeMap<Place, usize>) -> std::io::Result<Option<usize>> {
    let list = |dir: File| {
        let names = bu_sys::directory_names(&dir)?;
        std::io::Result::Ok((dir, names))
    };
    let top = Entry {
        parent: Some(top),
        name: Path::new("."),
    };
    let mut open = vec![list(top.open_directory()?)?];
    while let Some((parent, names)) = open.last_mut() {
        let Some(name) = names.pop() else {
            open.pop();
            continue;
        };
        let entry = Entry {
            parent: Some(parent),
            name: Path::new(&name),
        };
        let inner = || {
            if !entry.status()?.is_dir() {
                return Ok(None);
            }
            entry.open_directory().map(Some)
        };
        match inner() {
            Ok(Some(dir)) => match places.get(&place(&dir)?) {
                Some(&at) => return Ok(Some(at)),
                None => open.push(list(dir)?),
            },
            Ok(None) => {}
            // It is gone by now.
            Err(why) if why.kind() == ErrorKind::NotFound => {}
            Err(why) => return Err(why),
        }
    }
    Ok(None)
}
