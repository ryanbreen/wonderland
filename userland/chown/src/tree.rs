//! A walk through a tree that others can change meanwhile.
//!
//! Each file is addressed by its name in its open directory, and a directory counts only if
//! it is still the one that was looked at. So a link that somebody puts in the place of a
//! folder does not lead a change to files outside of the tree. Only the deepest directory
//! is open.
use bu_sys::{Child, Entry, Found};
use bu_walk::{verify_directory, Follow, Options};
use std::{
    collections::HashSet,
    ffi::OsString,
    fs::{self, File},
    io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

pub enum Event {
    Enter,
    /// After Enter, and what is in the directory. As in the original, one that cannot be read
    /// has none, so chown leaves it as it is.
    Leave,
    /// Not a directory, or nothing that can be looked at.
    Leaf,
    /// A directory on the way to itself.
    Cycle,
    Protected,
    /// The directory's names cannot be read, or not all of them.
    Unread(io::Error),
}

/// Where a file is.
#[derive(Clone, Copy)]
pub enum At<'a> {
    Name(Entry<'a>),
    /// A directory that was read.
    Open(&'a File),
}
impl<'a> At<'a> {
    /// An operand, or another name that does not start in an open directory.
    pub fn whole(name: &'a Path) -> Self {
        Self::Name(Entry { parent: None, name })
    }
    pub fn find(self, follow: bool) -> io::Result<Found<'a>> {
        match self {
            Self::Name(entry) => Found::open(entry, follow),
            Self::Open(dir) => Ok(dir.into()),
        }
    }
}

type Id = (u64, u64);

/// A directory whose files are being visited.
struct Level {
    path: PathBuf,
    id: Id,
    /// A link led here, and the link is what changes.
    link: bool,
    children: std::vec::IntoIter<Child>,
}

fn open(at: Entry, follow: bool, id: Id) -> io::Result<File> {
    let dir = at.open_read(follow, true)?;
    verify_directory(&dir, id).map(|()| dir)
}

/// The directory above the open one, by dot-dot, or by its name where that leads elsewhere,
/// as below a link, or may not be searched any more.
fn above(dir: Option<&File>, level: &Level) -> io::Result<File> {
    let up = |parent, name, follow| open(Entry { parent, name }, follow, level.id);
    up(dir, Path::new(".."), false).or_else(|_| up(None, &level.path, true))
}

/// Depth first. The names come as the file system gives them. `one_file_system` has no
/// effect. With `links`, Leave is about a link that led to a directory, not about the
/// directory.
pub fn walk(start: &Path, options: Options, links: bool, mut visit: impl FnMut(&Path, At, Event)) {
    let root = Path::new("/");
    let root = match options
        .preserve_root
        .then(|| fs::metadata(root))
        .transpose()
    {
        Ok(found) => found.map(|m| (m.dev(), m.ino())),
        Err(e) => return visit(root, At::whole(root), Event::Unread(e)),
    };
    let mut ancestors = HashSet::new();
    let mut levels: Vec<Level> = Vec::new();
    let mut parent = None;
    let mut path = start.to_owned();
    // The name of the file in its parent, and its kind if the parent says it.
    let (mut child, mut kind) = (OsString::from(start), 0);
    loop {
        let follow = match options.follow {
            Follow::Logical => true,
            Follow::Arguments => levels.is_empty(),
            Follow::Physical => false,
        };
        let entry = Entry {
            parent: parent.as_ref(),
            name: Path::new(&child),
        };
        let at = At::Name(entry);
        let is_leaf = match kind {
            0 | bu_sys::S_IFDIR => false,
            bu_sys::S_IFLNK => !follow,
            _ => true,
        };
        // Whoever changes the file finds out what is wrong with it.
        let look = (!is_leaf).then(|| Found::open(entry, follow)?.look());
        let look = look.and_then(io::Result::ok).filter(|look| look.is_dir());
        let mut entered = None;
        match look.map(|look| (look.dev, look.ino)) {
            None => visit(&path, at, Event::Leaf),
            Some(id) if Some(id) == root => visit(&path, at, Event::Protected),
            Some(id) if !ancestors.insert(id) => visit(&path, at, Event::Cycle),
            Some(id) => {
                visit(&path, at, Event::Enter);
                let itself = |entry| Found::open(entry, false)?.look();
                let link = links && follow && itself(entry).is_ok_and(|look| look.is_symlink());
                let read =
                    open(entry, follow, id).and_then(|dir| Ok((bu_sys::children(&dir)?, dir)));
                match read {
                    Ok((children, dir)) => entered = Some((children.into_iter(), dir, id, link)),
                    Err(e) => {
                        visit(&path, at, Event::Unread(e));
                        ancestors.remove(&id);
                    }
                }
            }
        }
        if let Some((children, dir, id, link)) = entered {
            parent = Some(dir);
            let path = std::mem::take(&mut path);
            levels.push(Level {
                path,
                id,
                link,
                children,
            });
        }
        loop {
            let Some(level) = levels.last_mut() else {
                return;
            };
            if let Some(next) = level.children.next() {
                path = level.path.join(&next.name);
                (child, kind) = (next.name, next.kind);
                break;
            }
            let Some(done) = levels.pop() else { return };
            ancestors.remove(&done.id);
            if let Some(dir) = parent.as_ref().filter(|_| !done.link) {
                visit(&done.path, At::Open(dir), Event::Leave);
            }
            let level = levels.last();
            let up = level.map(|level| above(parent.as_ref(), level));
            if done.link {
                let at = match (&up, done.path.file_name()) {
                    (Some(Ok(dir)), Some(name)) => At::Name(Entry {
                        parent: Some(dir),
                        name: Path::new(name),
                    }),
                    _ => At::whole(&done.path),
                };
                visit(&done.path, at, Event::Leave);
            }
            match (level, up) {
                (Some(_), Some(Ok(dir))) => parent = Some(dir),
                (Some(level), Some(Err(e))) => {
                    let at = At::whole(&level.path);
                    return visit(&level.path, at, Event::Unread(e));
                }
                _ => return,
            }
        }
    }
}

/// A folder makes way for a link to one outside, which has the same names. The walk is about
/// to enter it, or has read it.
#[test]
fn a_link_in_the_place_of_a_folder_leads_nowhere() -> io::Result<()> {
    use std::os::unix::fs::symlink;
    let root = std::env::temp_dir().join(format!("chown-tree-{}", std::process::id()));
    fs::create_dir(&root)?;
    let result = (|| {
        for (place, moment) in ["enter", "file"].iter().enumerate() {
            let top = root.join(moment);
            fs::create_dir_all(top.join("d/in"))?;
            fs::create_dir_all(top.join("out/in"))?;
            for name in ["d/a", "d/b", "d/in/c", "out/a", "out/b", "out/in/c"] {
                fs::write(top.join(name), "")?;
            }
            let id = |name: &str| top.join(name).symlink_metadata().map(|m| m.ino());
            let outside =
                ["out", "out/a", "out/b", "out/in", "out/in/c"].map(|name| id(name).unwrap());
            let mut swapped = false;
            let mut seen = 0;
            let mut unread = 0;
            walk(&top.join("d"), Options::default(), false, |_, at, event| {
                let now = match event {
                    Event::Enter => place == 0,
                    Event::Leaf => place == 1,
                    Event::Unread(_) => {
                        unread += 1;
                        false
                    }
                    _ => false,
                };
                if now && !swapped {
                    fs::rename(top.join("d"), top.join("moved")).unwrap();
                    symlink("out", top.join("d")).unwrap();
                    swapped = true;
                }
                if let Ok(look) = at.find(false).and_then(|found| found.look()) {
                    seen += 1;
                    assert!(!outside.contains(&look.ino), "{moment}");
                }
            });
            // The link itself, which is not left because nothing was read, or all of the folder:
            // two of its directories come twice.
            assert_eq!((seen, unread), [(2, 1), (7, 0)][place], "{moment}");
        }
        Ok(())
    })();
    fs::remove_dir_all(&root)?;
    result
}

/// As in the original, -h changes the links that -H and -L follow, and what is behind them.
#[test]
fn a_link_that_was_followed_can_be_what_changes() -> io::Result<()> {
    use std::os::unix::fs::symlink;
    let root = std::env::temp_dir().join(format!("chown-links-{}", std::process::id()));
    fs::create_dir_all(root.join("d"))?;
    let result = (|| {
        fs::create_dir(root.join("out"))?;
        fs::write(root.join("out/x"), "")?;
        symlink("d", root.join("l"))?;
        symlink("../out", root.join("d/k"))?;
        for (follow, links, expected) in [
            (Follow::Arguments, true, &["l/k", "l"][..]),
            (Follow::Arguments, false, &["l/k", "d"]),
            (Follow::Logical, true, &["l/k/x", "l/k", "l"]),
            (Follow::Logical, false, &["l/k/x", "out", "d"]),
        ] {
            let options = Options {
                follow,
                ..Default::default()
            };
            let mut left = Vec::new();
            walk(&root.join("l"), options, links, |_, at, event| {
                if matches!(event, Event::Leave | Event::Leaf) {
                    let look = at.find(false).and_then(|found| found.look());
                    left.push(look.unwrap().ino);
                }
            });
            let id = |name: &&str| root.join(name).symlink_metadata().unwrap().ino();
            let expected: Vec<u64> = expected.iter().map(id).collect();
            assert_eq!(left, expected, "{follow:?} {links}");
        }
        Ok(())
    })();
    fs::remove_dir_all(&root)?;
    result
}
