//! The files that a document may name, and how much work it may make.
use bu_sys::Entry;
use std::{
    fmt,
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};

/// The most that is read of one file, so that /dev/zero does not fill the memory.
const MOST: u64 = 64 << 20;

/// What the macros, strings, loops, and files of a stranger's page may cost together, in
/// everything that formats it. The longest pages that there are take a hundredth of it.
const STEPS: usize = 20_000_000;

/// What it costs to open a file, beside a step for each of its bytes.
const OPENING: usize = 10_000;

/// Which files the requests and commands of a document can read.
#[derive(Clone, Debug, Default)]
pub enum Reach {
    /// Any: the document is the user's own.
    #[default]
    Any,
    /// Those in some folders, for a page of a stranger's that is only read. A name that
    /// leads out of them, by its folders or by a link, is refused. What such a page
    /// tells a device to do is limited too, and it has to end some time.
    Below(Below),
}

/// The folders of a page, and the steps that are left to it. Copies share the steps.
#[derive(Clone, Debug)]
pub struct Below {
    folders: Vec<PathBuf>,
    left: Arc<AtomicUsize>,
}

/// The error for a file that is in none of the folders.
#[derive(Debug)]
struct Outside;

impl fmt::Display for Outside {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("it is outside of the page's own folders")
    }
}

impl std::error::Error for Outside {}

fn outside() -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, Outside)
}

/// Whether a file was refused because it is in none of the folders.
pub fn is_outside(error: &io::Error) -> bool {
    error.get_ref().is_some_and(|inner| inner.is::<Outside>())
}

impl Reach {
    /// The files below these folders.
    pub fn below(folders: Vec<PathBuf>) -> Self {
        Self::Below(Below {
            folders,
            left: Arc::new(AtomicUsize::new(STEPS)),
        })
    }

    /// Whether the document may be a stranger's.
    pub fn is_strict(&self) -> bool {
        matches!(self, Self::Below(_))
    }

    /// Take steps of what is left to a page. False means that it has gone on for too long,
    /// and then there are none left.
    pub fn pay(&self, steps: usize) -> bool {
        let Self::Below(Below { left, .. }) = self else {
            return true;
        };
        // One thread formats a page.
        let rest = left.load(Ordering::Relaxed).checked_sub(steps);
        left.store(rest.unwrap_or(0), Ordering::Relaxed);
        rest.is_some()
    }

    /// Open a file by its path from the current folder.
    pub fn open(&self, path: &Path) -> io::Result<File> {
        let Self::Below(Below { folders, .. }) = self else {
            return File::open(path);
        };
        regular(path)?;
        let own = path.canonicalize()?;
        let below = |folder: &PathBuf| {
            let folder = folder.canonicalize().ok()?;
            let rest = own.strip_prefix(&folder).ok()?.to_owned();
            Some((folder, rest))
        };
        let (folder, rest) = folders.iter().find_map(below).ok_or_else(outside)?;
        // Go down from there without following a link. One that somebody has put in the way
        // since is an error, and what is open now decides.
        let mut place = Entry {
            parent: None,
            name: &folder,
        }
        .pin_directory()?;
        let mut parts = rest.iter().peekable();
        while let Some(part) = parts.next() {
            let entry = Entry {
                parent: Some(&place),
                name: part.as_ref(),
            };
            if parts.peek().is_some() {
                place = entry.pin_directory_nofollow()?;
                continue;
            }
            let file = entry.open_read(false, false)?;
            return match file.metadata()?.is_file() {
                true => Ok(file),
                false => Err(irregular()),
            };
        }
        Err(irregular())
    }

    /// The path of a file that a document names: in one of `folders` or else in the
    /// current one, and for a page in one of its own.
    pub fn find(&self, name: &Path, folders: &[PathBuf]) -> PathBuf {
        let own = match self {
            Self::Any => &[][..],
            Self::Below(below) => &below.folders,
        };
        let mut paths = folders
            .iter()
            .chain(own)
            .filter(|_| name.is_relative())
            .map(|folder| folder.join(name));
        paths
            .find(|path| path.exists())
            .unwrap_or_else(|| name.to_owned())
    }

    /// The contents of such a file, which count as steps of a page.
    pub fn read(&self, name: &Path, folders: &[PathBuf]) -> io::Result<Vec<u8>> {
        let spent = || io::Error::other("the page reads too much");
        if !self.pay(OPENING) {
            return Err(spent());
        }
        let mut file = self.open(&self.find(name, folders))?;
        let mut text = Vec::new();
        if !self.is_strict() && file.metadata()?.is_file() {
            file.read_to_end(&mut text)?;
        } else if file.take(MOST + 1).read_to_end(&mut text)? as u64 > MOST {
            return Err(io::Error::other("it is too long"));
        }
        match self.pay(text.len()) {
            true => Ok(text),
            false => Err(spent()),
        }
    }
}

fn irregular() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "not a regular file")
}

/// Refuse a file that a page names when it is not a regular one: reading a
/// terminal, a pipe, or a device such as /dev/zero may never end.
pub fn regular(path: &Path) -> io::Result<()> {
    match fs::metadata(path)?.is_file() {
        true => Ok(()),
        false => Err(irregular()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn a_page_reads_only_what_is_in_its_folders() {
        let top = std::env::temp_dir().join(format!("bu-reach-{}", std::process::id()));
        let tree = top.join("tree");
        fs::create_dir_all(tree.join("man1")).unwrap();
        fs::write(tree.join("man1/a.1"), "mine").unwrap();
        fs::write(top.join("secret"), "theirs").unwrap();
        symlink("a.1", tree.join("man1/inside")).unwrap();
        symlink("../../secret", tree.join("man1/outside")).unwrap();
        symlink(&top, tree.join("up")).unwrap();
        let reach = Reach::below(vec![tree.clone()]);
        let read = |name: &str| reach.read(Path::new(name), &[]).map_err(|e| e.kind());
        let refused = Err(io::ErrorKind::PermissionDenied);
        for name in ["man1/a.1", "man1/inside", "man1/../man1/a.1"] {
            assert_eq!(read(name), Ok(b"mine".to_vec()), "{name}");
        }
        for name in ["../secret", "man1/outside", "up/secret", "/etc/passwd"] {
            assert_eq!(read(name), refused, "{name}");
        }
        assert_eq!(read("/dev/null"), Err(io::ErrorKind::InvalidInput));
        assert_eq!(read("man1"), Err(io::ErrorKind::InvalidInput));
        // A folder that comes and goes as a link never leads out.
        let (real, link) = (top.join("tree/man1"), top.join("away"));
        symlink(&top, &link).unwrap();
        fs::write(top.join("a.1"), "theirs").unwrap();
        let done = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                while !done.load(Ordering::Relaxed) {
                    let aside = top.join("aside");
                    for (from, to) in [
                        (&real, &aside),
                        (&link, &real),
                        (&real, &link),
                        (&aside, &real),
                    ] {
                        fs::rename(from, to).unwrap();
                    }
                }
            });
            for _ in 0..2000 {
                if let Ok(text) = reach.read(Path::new("man1/a.1"), &[]) {
                    assert_eq!(text, b"mine");
                }
            }
            done.store(true, Ordering::Relaxed);
        });
        fs::remove_dir_all(top).unwrap();
    }

    #[test]
    fn copies_share_the_steps() {
        let page = Reach::below(Vec::new());
        let part = page.clone();
        assert!(part.pay(STEPS / 2) && page.pay(STEPS / 2) && !part.pay(1) && !page.pay(1));
        assert!(Reach::Any.pay(usize::MAX));
    }
}
