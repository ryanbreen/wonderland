//! The files that a document may name, and how much work it may make.
use bu_sys::Entry;
use std::{
    fmt,
    fs::{self, File},
    io::{self, Read},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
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

/// How many bytes everything that a stranger's page writes and keeps may take: its text on
/// the way to the output, macros, strings, registers, and all else. A program counts them
/// when `bu_sys::held::Held` is its allocator.
const KEPT: usize = 96 << 20;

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

/// The folders of a page, and what is left to it. Copies share that.
#[derive(Clone, Debug)]
pub struct Below {
    /// Where the names of files are looked up, in order.
    places: Vec<PathBuf>,
    folders: Vec<Arc<Folder>>,
    left: Arc<AtomicUsize>,
    /// The bytes that the program held before the page.
    before: usize,
    /// Who can read what is made of the page.
    readers: Readers,
    /// Something was asked for that not all of them may read.
    private: Arc<AtomicBool>,
}

/// Who can read what is made of a page. Only what they may read anyway goes into it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Readers {
    /// Only the user.
    Own,
    /// Whoever may go into the hierarchy.
    Hierarchy,
    Everybody,
}

/// A folder that is open from the start, so that it stays the same one when somebody puts
/// another, or a link, in its place.
#[derive(Debug)]
struct Folder {
    /// As it was named, and without links.
    path: PathBuf,
    real: PathBuf,
    open: File,
    /// Everybody may go into it.
    public: bool,
}

impl Folder {
    fn open(path: &Path) -> io::Result<Self> {
        let real = path.canonicalize()?;
        let top = Entry {
            parent: None,
            name: Path::new("/"),
        }
        .pin_directory()?;
        let mut public = is_open_to_all(&top)?;
        let rest = real.strip_prefix("/").map_err(io::Error::other)?;
        Ok(Self {
            path: path.to_owned(),
            open: descend(top, rest, &mut public)?,
            real,
            public,
        })
    }
}

/// Whether everybody may go into an open folder.
fn is_open_to_all(folder: &File) -> io::Result<bool> {
    Ok(folder.metadata()?.mode() & 0o001 != 0)
}

/// Go down from a folder without following a link. One that somebody has put in the way is
/// an error. `public` stays true if everybody may go there.
fn descend(mut place: File, rest: &Path, public: &mut bool) -> io::Result<File> {
    for part in rest {
        place = Entry {
            parent: Some(&place),
            name: part.as_ref(),
        }
        .pin_directory_nofollow()?;
        *public &= is_open_to_all(&place)?;
    }
    Ok(place)
}

/// Whether everybody may go into a folder.
pub fn is_public(folder: &Path) -> bool {
    Folder::open(folder).is_ok_and(|folder| folder.public)
}

/// The hierarchies that the user names, with -M, MANPATH, or a configuration. They are taken
/// as they are.
#[derive(Clone, Debug, Default)]
pub struct Named(Vec<Arc<Folder>>);

impl Named {
    /// Open each of them, but for those that cannot be opened.
    pub fn open(paths: &[PathBuf]) -> Self {
        let folders = paths.iter().filter(|path| !path.as_os_str().is_empty());
        let folders = folders.filter_map(|path| Folder::open(path).ok());
        Self(folders.map(Arc::new).collect())
    }
}

/// The folder that a page's own place gives, which the user has not named. One that holds
/// much more than pages is none, wherever it came from.
#[derive(Clone, Debug, Default)]
pub struct Own(Option<Arc<Folder>>);

impl Own {
    pub fn open(path: &Path) -> Self {
        let folder = Folder::open(path).ok();
        Self(folder.filter(|f| !is_common(&f.real)).map(Arc::new))
    }
}

/// Whether a folder holds much more than pages: the top one, a home folder, or one for
/// temporary files.
pub fn is_common(folder: &Path) -> bool {
    let real = |path: &Path| path.canonicalize().ok();
    let here = match folder.as_os_str().is_empty() {
        true => Path::new("."),
        false => folder,
    };
    let Some(folder) = real(here) else {
        return false;
    };
    let Some(above) = folder.parent() else {
        return true;
    };
    let is = |path: &Path| real(path).is_some_and(|path| path == folder);
    let homes = ["/home", "/Users"].map(Path::new);
    ["/tmp", "/var/tmp", "/root", "/var/root"]
        .map(Path::new)
        .into_iter()
        .any(is)
        || is(&std::env::temp_dir())
        || std::env::var_os("HOME").is_some_and(|home| is(Path::new(&home)))
        || homes
            .into_iter()
            .any(|homes| real(homes).is_some_and(|homes| homes == above))
}

/// Why a file was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// It is in none of the folders.
    Outside,
    /// Not everybody may read it, and what is made of it is for everybody.
    Private,
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Outside => "it is outside of the page's own folders",
            Self::Private => "not everybody may read it",
        })
    }
}

impl std::error::Error for Refusal {}

impl From<Refusal> for io::Error {
    fn from(why: Refusal) -> Self {
        Self::new(io::ErrorKind::PermissionDenied, why)
    }
}

/// Whether a file was refused for one of these reasons.
pub fn is_refusal(error: &io::Error) -> bool {
    error.get_ref().is_some_and(|inner| inner.is::<Refusal>())
}

impl Reach {
    /// The files below these folders. A name is looked up in `root` first, if there is one.
    pub fn below(root: Option<&Path>, named: &Named, own: Own) -> Self {
        let folders: Vec<_> = named.0.iter().cloned().chain(own.0).collect();
        let root = root.filter(|root| !root.as_os_str().is_empty());
        let places = folders.iter().map(|folder| folder.path.as_path());
        Self::Below(Below {
            places: root.into_iter().chain(places).map(Into::into).collect(),
            folders,
            left: Arc::new(AtomicUsize::new(STEPS)),
            before: bu_sys::held::bytes(),
            readers: Readers::Own,
            private: Arc::default(),
        })
    }

    /// The same for a page of which others can read what is made of it.
    pub fn for_readers(mut self, readers: Readers) -> Self {
        if let Self::Below(below) = &mut self {
            below.readers = readers;
        }
        self
    }

    /// Whether the document asked for a file that not everybody may read, and that was refused
    /// for this.
    pub fn is_private(&self) -> bool {
        matches!(self, Self::Below(below) if below.private.load(Ordering::Relaxed))
    }

    /// Whether the document may be a stranger's.
    pub fn is_strict(&self) -> bool {
        matches!(self, Self::Below(_))
    }

    /// Take steps of what is left to a page. False means that it has gone on for too long,
    /// or keeps too much, and then there are none left.
    pub fn pay(&self, steps: usize) -> bool {
        let Self::Below(Below { left, before, .. }) = self else {
            return true;
        };
        // One thread formats a page.
        let rest = left.load(Ordering::Relaxed).checked_sub(steps);
        let rest = rest.filter(|_| bu_sys::held::bytes().saturating_sub(*before) <= KEPT);
        left.store(rest.unwrap_or(0), Ordering::Relaxed);
        rest.is_some()
    }

    /// Open a file by its path from the current folder.
    pub fn open(&self, path: &Path) -> io::Result<File> {
        let Self::Below(below) = self else {
            return File::open(path);
        };
        regular(path)?;
        let real = path.canonicalize()?;
        let rest = |folder: &Arc<Folder>| {
            let rest = real.strip_prefix(&folder.real).ok()?.to_owned();
            Some((folder.clone(), rest))
        };
        let found = below.folders.iter().find_map(rest);
        let (folder, rest) = found.ok_or(Refusal::Outside)?;
        let (Some(above), Some(name)) = (rest.parent(), rest.file_name()) else {
            return Err(irregular());
        };
        let mut public = folder.public || below.readers == Readers::Hierarchy;
        let place = descend(folder.open.try_clone()?, above, &mut public)?;
        // What is open now decides.
        let file = Entry {
            parent: Some(&place),
            name: name.as_ref(),
        }
        .open_read(false, false)?;
        let meta = file.metadata()?;
        if !meta.is_file() {
            return Err(irregular());
        }
        if below.readers != Readers::Own && !(public && meta.mode() & 0o004 != 0) {
            below.private.store(true, Ordering::Relaxed);
            return Err(Refusal::Private.into());
        }
        Ok(file)
    }

    /// The path of a file that a document names: in one of `folders` or else in the
    /// current one, and for a page in one of its own.
    pub fn find(&self, name: &Path, folders: &[PathBuf]) -> PathBuf {
        let own = match self {
            Self::Any => &[][..],
            Self::Below(below) => &below.places,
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
        let named = Named::open(std::slice::from_ref(&tree));
        let read = |name: &str| {
            let reach = Reach::below(None, &named, Own::default());
            reach.read(Path::new(name), &[]).map_err(|e| e.kind())
        };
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
                assert!(read("man1/a.1").map_or(true, |text| text == b"mine"));
            }
            done.store(true, Ordering::Relaxed);
        });
        // The hierarchy is the folder that was opened, also when another one has its name.
        fs::write(tree.join("b"), "mine").unwrap();
        fs::write(top.join("b"), "theirs").unwrap();
        assert_eq!(read("b"), Ok(b"mine".to_vec()));
        fs::rename(&tree, top.join("moved")).unwrap();
        symlink(&top, &tree).unwrap();
        assert_eq!(read("b"), refused);
        fs::remove_file(&tree).unwrap();
        fs::create_dir(&tree).unwrap();
        fs::write(tree.join("b"), "theirs").unwrap();
        assert_eq!(read("b"), Ok(b"mine".to_vec()));
        fs::remove_dir_all(top).unwrap();
    }

    #[test]
    fn only_a_folder_that_was_named_can_be_a_common_one() {
        for folder in ["/", "/tmp", "/var/tmp"] {
            let path = Path::new(folder);
            assert!(Own::open(path).0.is_none(), "{folder}");
            assert_eq!(Named::open(&[path.into()]).0.len(), 1, "{folder}");
        }
    }

    #[test]
    fn copies_share_the_steps() {
        let page = Reach::below(None, &Named::default(), Own::default());
        let part = page.clone();
        assert!(part.pay(STEPS / 2) && page.pay(STEPS / 2) && !part.pay(1) && !page.pay(1));
        assert!(Reach::Any.pay(usize::MAX));
    }
}
