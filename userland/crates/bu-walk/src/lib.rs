//! Depth-first traversal, one operand per call. Children are ordered by raw
//! path bytes, or as the file system gives them. Enter precedes the children,
//! Leave follows them (also on a directory read error). Leaves,
//! skipped directories and lookup errors are single events. Only active ancestors
//! participate in cycle detection.
//! Callers choose how to report errors and whether to act on links or targets.
//! This path-based enumeration does not protect mutations against renames.
#![forbid(unsafe_code)]
use std::{
    collections::HashSet,
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};
pub mod far;
mod pattern;
pub mod tree;
pub use pattern::{
    matches, matches_bytes, matches_components, matches_in, matches_in_locale, matches_path_suffix,
};

/// A name can be replaced between lookup and open. Check the handle before use.
pub fn verify_directory(dir: &fs::File, expected: (u64, u64)) -> io::Result<()> {
    let found = dir.metadata()?;
    if (found.dev(), found.ino()) == expected {
        Ok(())
    } else {
        Err(changed())
    }
}
fn changed() -> io::Error {
    io::Error::other("directory changed during traversal")
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub enum Follow {
    /// -P
    #[default]
    Physical,
    /// -H
    Arguments,
    /// -L
    Logical,
}
#[derive(Default, Clone, Copy)]
pub struct Options {
    pub follow: Follow,
    pub one_file_system: bool,
    pub preserve_root: bool,
    /// Visit the names of a directory as the file system gives them, unsorted.
    pub unsorted: bool,
    /// Only for `tree::walk`: open what the directory above calls a directory without a look
    /// at it first. Enter comes before that. It has no effect with `preserve_root`.
    pub direct: bool,
    /// Only for `tree::walk`: nothing is changed, so a directory is the one that was opened,
    /// whatever was there at the look before. An automount point is another one once it is
    /// open. `Opened` comes after Enter then.
    pub reads: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Node {
    pub dev: u64,
    pub ino: u64,
    pub directory: bool,
    pub symlink: bool,
}
impl Node {
    fn id(self) -> (u64, u64) {
        (self.dev, self.ino)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Event {
    Enter,
    Leave,
    Leaf(Node),
    Cycle,
    Boundary,
    Protected,
}

pub trait FileSystem {
    fn stat(&self, path: &Path, follow: bool) -> io::Result<Node>;
    /// Immediate child paths joined to the parent, excluding dot and dot-dot.
    fn children(&self, path: &Path) -> io::Result<Vec<PathBuf>>;
}
pub struct Disk;
impl FileSystem for Disk {
    fn stat(&self, path: &Path, follow: bool) -> io::Result<Node> {
        let meta = if follow {
            far::metadata(path)?
        } else {
            far::symlink_metadata(path)?
        };
        Ok(Node {
            dev: meta.dev(),
            ino: meta.ino(),
            directory: meta.is_dir(),
            symlink: meta.is_symlink(),
        })
    }
    fn children(&self, path: &Path) -> io::Result<Vec<PathBuf>> {
        let dir = far::at(path, |entry| entry.open_read(true, true))?;
        let children = bu_sys::children(&dir)?.into_iter();
        Ok(children.map(|child| path.join(child.name)).collect())
    }
}

enum Step {
    Visit(PathBuf),
    Finish(PathBuf, (u64, u64)),
}

/// A failed root lookup with preservation enabled aborts before the first visit.
/// Followed dangling links yield a lookup error. A mount boundary is reported
/// without descent, relative to the device of the resolved operand.
pub fn walk(
    fs: &impl FileSystem,
    start: &Path,
    options: Options,
    mut visit: impl FnMut(&Path, io::Result<Event>),
) {
    let protected = if options.preserve_root {
        match fs.stat(Path::new("/"), true) {
            Ok(n) => Some(n.id()),
            Err(e) => {
                visit(Path::new("/"), Err(e));
                return;
            }
        }
    } else {
        None
    };
    let mut ancestors = HashSet::new();
    let mut device = None;
    let mut stack = vec![Step::Visit(start.to_owned())];
    while let Some(step) = stack.pop() {
        let path = match step {
            Step::Finish(path, id) => {
                ancestors.remove(&id);
                visit(&path, Ok(Event::Leave));
                continue;
            }
            Step::Visit(path) => path,
        };
        let follow = options.follow == Follow::Logical
            || (options.follow == Follow::Arguments && device.is_none());
        let node = match fs.stat(&path, follow) {
            Ok(node) => node,
            Err(e) => {
                visit(&path, Err(e));
                continue;
            }
        };
        let root_dev = *device.get_or_insert(node.dev);
        let event = if Some(node.id()) == protected {
            Event::Protected
        } else if options.one_file_system && node.dev != root_dev {
            Event::Boundary
        } else if !node.directory {
            Event::Leaf(node)
        } else if !ancestors.insert(node.id()) {
            Event::Cycle
        } else {
            Event::Enter
        };
        visit(&path, Ok(event));
        if event == Event::Enter {
            let children = fs.children(&path);
            stack.push(Step::Finish(path.clone(), node.id()));
            match children {
                Ok(mut entries) => {
                    if !options.unsorted {
                        entries.sort_unstable_by(|a, b| a.as_os_str().cmp(b.as_os_str()));
                    }
                    stack.extend(entries.into_iter().rev().map(Step::Visit));
                }
                Err(e) => visit(&path, Err(e)),
            }
        }
    }
}

#[test]
fn order_of_names() {
    struct Shelf;
    impl FileSystem for Shelf {
        fn stat(&self, path: &Path, _: bool) -> io::Result<Node> {
            Ok(Node {
                dev: 1,
                ino: path.as_os_str().len() as u64,
                directory: path == Path::new("r") || path == Path::new("r/m"),
                symlink: false,
            })
        }
        fn children(&self, path: &Path) -> io::Result<Vec<PathBuf>> {
            Ok(["z", "m", "a"].map(|name| path.join(name)).into())
        }
    }
    let list = |unsorted| {
        let mut names = Vec::new();
        let options = Options {
            unsorted,
            ..Options::default()
        };
        walk(&Shelf, Path::new("r"), options, |path, event| {
            if !matches!(event, Ok(Event::Leave)) {
                names.push(path.to_str().unwrap().to_owned());
            }
        });
        names
    };
    assert_eq!(
        list(false),
        ["r", "r/a", "r/m", "r/m/a", "r/m/m", "r/m/z", "r/z"]
    );
    assert_eq!(
        list(true),
        ["r", "r/z", "r/m", "r/m/z", "r/m/m", "r/m/a", "r/a"]
    );
}

#[test]
fn glob_on_native_paths() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    let name = OsStr::from_bytes(b"a\xff\xfe");
    assert!(matches(OsStr::from_bytes(b"a?\xfe"), name));
    assert!(!matches("a?�", name));
}
