//! A walk through a tree that others can change meanwhile.
//!
//! Each file is addressed by its name in its open directory, and a directory counts only if
//! it is still the one that was looked at, except for a walk that only reads. So a link that
//! somebody puts in the place of a folder does not lead a change to files outside of the tree.
//! Only the few deepest directories are open.
use crate::{
    far::{self, Far},
    Follow, Options,
};
use bu_sys::{Child, Entry, Found};
use std::{
    collections::HashSet,
    ffi::{OsStr, OsString},
    fs::{self, File},
    io,
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::MetadataExt,
    },
    path::Path,
};

pub enum Event {
    Enter,
    /// Only with `reads`: the device and number of the directory that was opened after Enter.
    Opened(u64, u64),
    /// After Enter, and what is in the directory. As in the original, one that cannot be read
    /// has none, so chown leaves it as it is.
    Leave,
    /// Not a directory, or nothing that can be looked at. This has the bits of the mode that
    /// say the kind, or 0 where nothing says it.
    Leaf(u32),
    /// A directory on the way to itself. With `direct`, this can come after Enter.
    Cycle,
    Protected,
    /// The directory's names cannot be read, or not all of them.
    Unread(io::Error),
}

/// What the visitor wants. All but `Stop` are alike for anything but Enter and Opened.
pub enum Next {
    On,
    /// Stay out of the directory. Nothing more comes about it.
    Skip,
    Stop,
}

/// Where a file is.
#[derive(Clone, Copy)]
pub enum At<'a> {
    Name(Entry<'a>),
    /// A name in a directory where nobody else can put another file in its place.
    Own(Entry<'a>),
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
            Self::Own(entry) if !follow => Found::named(entry),
            Self::Name(entry) | Self::Own(entry) => Found::open(entry, follow),
            Self::Open(dir) => Ok(dir.into()),
        }
    }
    pub fn entry(self) -> Option<Entry<'a>> {
        match self {
            Self::Name(entry) | Self::Own(entry) => Some(entry),
            Self::Open(_) => None,
        }
    }
}

type Id = (u64, u64);

/// How many directories are open at once, if the process may have so many files open. Another
/// one above is opened again when its turn comes.
const OPEN: usize = 16;

/// A directory whose files are being visited.
struct Level {
    /// Where its name ends in the path.
    end: usize,
    dir: Dir,
    /// A link led here, and the link is what changes.
    link: bool,
    children: std::vec::IntoIter<Child>,
}

struct Dir {
    id: Id,
    /// This is none if there are too many below.
    file: Option<File>,
    /// Whether only we and the superuser can change what its names stand for.
    own: bool,
}

/// Open a directory, which has to be the one with the ID, if there is one. ME is our user.
fn open(at: Entry, follow: bool, id: Option<Id>, me: u32) -> io::Result<Dir> {
    let file = at.open_read(follow, true)?;
    let look = Found::from(&file).look()?;
    let found = (look.dev, look.ino);
    if id.is_some_and(|id| id != found) {
        return Err(crate::changed());
    }
    Ok(Dir {
        id: found,
        file: Some(file),
        own: look.is_kept_by(me),
    })
}

/// The directory above another one, by dot-dot, or by its name where that leads elsewhere,
/// as below a link, or may not be searched any more.
fn above(dir: Option<&File>, path: &[u8], id: Id, me: u32) -> io::Result<Dir> {
    let parent = Entry { parent: dir, name: Path::new("..") };
    open(parent, false, Some(id), me)
        .or_else(|_| far::at(name(path), |entry| open(entry, true, Some(id), me)))
}

fn name(path: &[u8]) -> &Path {
    Path::new(OsStr::from_bytes(path))
}

/// Depth first. The names come as the file system gives them. `one_file_system` has no
/// effect. With `links`, Leave is about a link that led to a directory, not about the
/// directory.
pub fn walk(
    start: &Path,
    options: Options,
    links: bool,
    mut visit: impl FnMut(&Path, At, Event) -> Next,
) {
    let root = Path::new("/");
    let root = match options
        .preserve_root
        .then(|| fs::metadata(root))
        .transpose()
    {
        Ok(found) => found.map(|m| (m.dev(), m.ino())),
        Err(e) => {
            visit(root, At::whole(root), Event::Unread(e));
            return;
        }
    };
    let (_, me) = bu_sys::user_ids();
    let open_at_once = bu_sys::shell::most_open().min(OPEN);
    let mut ancestors = HashSet::new();
    let mut levels: Vec<Level> = Vec::new();
    let mut path = OsString::from(start).into_vec();
    // The name of the file in its parent, and its kind if the parent says it.
    let far = Far::of(start);
    let (mut child, mut kind) = (far.as_ref().map_or(start, |far| far.rest).into(), 0);
    loop {
        let follow = match options.follow {
            Follow::Logical => true,
            Follow::Arguments => levels.is_empty(),
            Follow::Physical => false,
        };
        let above_it = levels.last().map(|level| &level.dir);
        let first = far.as_ref().map(|far| &far.folder);
        let entry = Entry {
            parent: above_it.map_or(first, |dir| dir.file.as_ref()),
            name: Path::new(&child),
        };
        let at = match above_it {
            Some(dir) if dir.own => At::Own(entry),
            _ => At::Name(entry),
        };
        let here = name(&path);
        let is_leaf = match kind {
            0 | bu_sys::S_IFDIR => false,
            bu_sys::S_IFLNK => !follow,
            _ => true,
        };
        let direct = options.direct && root.is_none() && !follow && kind == bu_sys::S_IFDIR;
        // Whoever changes the file finds out what is wrong with it.
        let look = (!is_leaf && !direct).then(|| at.find(follow)?.look());
        let look = look.and_then(io::Result::ok);
        let id = look.filter(|look| look.is_dir());
        let id = id.map(|look| (look.dev, look.ino));
        let mut entered = None;
        let next = match id {
            None if !direct => {
                let known = look.map_or(0, |look| look.mode & bu_sys::S_IFMT);
                visit(here, at, Event::Leaf(if is_leaf { kind } else { known }))
            }
            Some(id) if Some(id) == root => visit(here, at, Event::Protected),
            Some(id) if ancestors.contains(&id) => visit(here, at, Event::Cycle),
            _ => match visit(here, at, Event::Enter) {
                Next::On => {
                    let itself = |entry| Found::open(entry, false)?.look();
                    let link = links && follow && itself(entry).is_ok_and(|look| look.is_symlink());
                    let held = id.filter(|_| !options.reads);
                    let mut next = Next::On;
                    let read = open(entry, follow, held, me).and_then(|dir| {
                        // `open` has just put the file there.
                        let file = dir.file.as_ref().ok_or(io::ErrorKind::NotFound)?;
                        if options.reads && !ancestors.contains(&dir.id) {
                            next = visit(here, At::Open(file), Event::Opened(dir.id.0, dir.id.1));
                            if !matches!(next, Next::On) {
                                return Ok((Vec::new(), dir));
                            }
                        }
                        Ok((bu_sys::children(file)?, dir))
                    });
                    match read {
                        Ok(_) if !matches!(next, Next::On) => next,
                        Ok((_, dir)) if !ancestors.insert(dir.id) => visit(here, at, Event::Cycle),
                        Ok((children, dir)) => {
                            entered = Some(Level {
                                end: path.len(),
                                dir,
                                link,
                                children: children.into_iter(),
                            });
                            Next::On
                        }
                        Err(e) => visit(here, at, Event::Unread(e)),
                    }
                }
                next => next,
            },
        };
        if matches!(next, Next::Stop) {
            return;
        }
        if let Some(level) = entered {
            levels.push(level);
            let far = levels.len().checked_sub(open_at_once + 1);
            if let Some(level) = far.and_then(|i| levels.get_mut(i)) {
                level.dir.file = None;
            }
        }
        loop {
            let Some(level) = levels.last_mut() else {
                return;
            };
            path.truncate(level.end);
            if let Some(next) = level.children.next() {
                if !path.is_empty() && !path.ends_with(b"/") {
                    path.push(b'/');
                }
                path.extend_from_slice(next.name.as_bytes());
                (child, kind) = (next.name, next.kind);
                break;
            }
            let Some(done) = levels.pop() else { return };
            ancestors.remove(&done.dir.id);
            if let Some(dir) = done.dir.file.as_ref().filter(|_| !done.link) {
                if let Next::Stop = visit(name(&path), At::Open(dir), Event::Leave) {
                    return;
                }
            }
            let up = levels.last_mut().and_then(|level| {
                if level.dir.file.is_some() {
                    return None;
                }
                let up = above(done.dir.file.as_ref(), &path[..level.end], level.dir.id, me);
                up.map(|dir| level.dir = dir).err()
            });
            if done.link {
                let dir = levels.last().and_then(|level| level.dir.file.as_ref());
                let at = match (dir, name(&path).file_name()) {
                    (Some(dir), Some(name)) => At::Name(Entry {
                        parent: Some(dir),
                        name: Path::new(name),
                    }),
                    _ => At::whole(name(&path)),
                };
                if let Next::Stop = visit(name(&path), at, Event::Leave) {
                    return;
                }
            }
            if let (Some(level), Some(e)) = (levels.last(), up) {
                let whole = name(&path[..level.end]);
                visit(whole, At::whole(whole), Event::Unread(e));
                return;
            }
        }
    }
}

/// More levels than are open at once, and as many files as in a list of the names.
#[test]
fn a_deep_tree_is_seen_whole() -> io::Result<()> {
    let root = std::env::temp_dir().join(format!("walk-deep-{}", std::process::id()));
    fs::create_dir(&root)?;
    let result = (|| {
        let mut dir = root.clone();
        let mut expected = vec![];
        for level in 0..3 * OPEN {
            for name in ["a", "z"] {
                fs::write(dir.join(name), "")?;
                expected.push(dir.join(name));
            }
            dir.push(format!("d{level}"));
            fs::create_dir(&dir)?;
        }
        for direct in [false, true] {
            let options = Options {
                direct,
                ..Default::default()
            };
            let (mut files, mut inside) = (vec![], 0);
            walk(&root, options, false, |path, at, event| {
                match event {
                    Event::Enter => inside += 1,
                    Event::Leave => inside -= 1,
                    Event::Leaf(kind) => {
                        assert_eq!(kind, bu_sys::S_IFREG);
                        let look = at.find(false).and_then(|found| found.look()).unwrap();
                        assert_eq!(look.ino, fs::metadata(path).unwrap().ino());
                        files.push(path.to_owned());
                    }
                    _ => panic!("{}", path.display()),
                }
                Next::On
            });
            files.sort();
            expected.sort();
            assert_eq!((&files, inside), (&expected, 0));
            let mut folders = 0;
            walk(&root, options, false, |path, _, event| match event {
                Event::Enter if path.ends_with("d1") => Next::Skip,
                Event::Enter if path.ends_with("d2") => panic!("inside of what was skipped"),
                Event::Enter => {
                    folders += 1;
                    Next::On
                }
                _ => Next::On,
            });
            assert_eq!(folders, 2);
        }
        Ok(())
    })();
    fs::remove_dir_all(&root)?;
    result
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
                    Event::Leaf(_) => place == 1,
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
                Next::On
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

/// A walk that only reads takes the folder that it opened, as where a file system is mounted by
/// the opening, and comes back up to it from more levels than are open at once.
#[test]
fn a_walk_that_reads_takes_what_it_opened() -> io::Result<()> {
    let root = std::env::temp_dir().join(format!("walk-reads-{}", std::process::id()));
    fs::create_dir(&root)?;
    let result = (|| {
        for (follow, direct, place) in
            [(Follow::Physical, false, ""), (Follow::Physical, true, "d"), (Follow::Logical, false, "d")]
        {
            let top = root.join("top");
            let point = top.join(place);
            fs::create_dir_all(&point)?;
            let mut dir = root.join("other");
            fs::create_dir(&dir)?;
            let other = fs::metadata(&dir)?;
            for _ in 0..2 * OPEN {
                fs::write(dir.join("a"), "")?;
                fs::write(dir.join("z"), "")?;
                dir.push("in");
                fs::create_dir(&dir)?;
            }
            let options = Options { follow, direct, reads: true, ..Default::default() };
            let (mut files, mut opened) = (0, false);
            walk(&top, options, false, |path, at, event| {
                match event {
                    Event::Enter if path == point => {
                        fs::rename(path, root.join("before")).unwrap();
                        fs::rename(root.join("other"), path).unwrap();
                    }
                    Event::Opened(dev, ino) if path == point => {
                        let look = at.find(false).and_then(|found| found.look()).unwrap();
                        assert_eq!((dev, ino), (look.dev, look.ino));
                        opened = (dev, ino) == (other.dev(), other.ino());
                    }
                    Event::Enter | Event::Opened(..) | Event::Leave => (),
                    Event::Leaf(_) => files += 1,
                    _ => panic!("{}", path.display()),
                }
                Next::On
            });
            assert!(opened && files == 4 * OPEN, "{follow:?} {direct} {files}");
            fs::remove_dir_all(&top)?;
            fs::remove_dir(root.join("before"))?;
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
                if matches!(event, Event::Leave | Event::Leaf(_)) {
                    let look = at.find(false).and_then(|found| found.look());
                    left.push(look.unwrap().ino);
                }
                Next::On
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
