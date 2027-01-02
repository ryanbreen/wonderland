//! What removes an operand, for this program and for the `rm` that bash has as a built-in.
use bu_sys::{Child, Entry, Status};
use std::{
    collections::HashSet,
    ffi::OsStr,
    fs::{self, File},
    io,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::Path,
    time::{Duration, Instant},
};

/// Why something stays.
pub enum Problem {
    System(io::Error),
    /// The operand ends with the name `.` or `..`.
    Dots,
    Root,
    /// It is on another device than the operand.
    Device,
    /// The operand is on another device than the directory that it is in.
    Mount,
    Cycle,
    /// The user wants to keep it.
    Declined,
}

impl From<io::Error> for Problem {
    fn from(error: io::Error) -> Self {
        Self::System(error)
    }
}

/// Who removes, and tells the user of it.
pub trait Host {
    /// What can end the work early.
    type End;
    /// Whether there are questions at all.
    const ASKS: bool = false;
    /// The next file is about to go.
    fn goes_on(&mut self) -> Result<(), Self::End>;
    fn failed(&mut self, path: &Path, why: &Problem);
    /// A directory stays because of something in it, of which `failed` told.
    fn stays(&mut self, _path: &Path, _why: &Problem) {}
    fn removed(&mut self, _path: &Path, _directory: bool) {}
    /// Whether what is in a directory, which is open now, may go too.
    fn enters(&mut self, _directory: &File) -> io::Result<bool> {
        Ok(true)
    }
    /// The names in a directory.
    fn lists(&mut self, directory: &File) -> io::Result<Vec<Child>> {
        bu_sys::children(directory)
    }
    fn confirms(&mut self, _question: String) -> bool {
        true
    }
}

pub struct Remover<H> {
    pub host: H,
    /// `force`, `always`, or another word.
    pub ask: &'static str,
    /// Ask before removing a write-protected entry.
    pub guard: bool,
    pub recursive: bool,
    /// Remove empty directories too.
    pub dir: bool,
    pub one_file_system: bool,
    /// Keep an operand that is a mount point.
    pub keeps_mounts: bool,
    /// Whether a link with a slash behind it stands for what is in the directory that it
    /// leads to.
    pub through_links: bool,
    /// The number of the root directory, which stays.
    pub root: Option<(u64, u64)>,
}

/// A directory whose entries are being removed.
struct Level {
    path_len: usize,
    status: Status,
    children: std::vec::IntoIter<Child>,
    /// An entry could not be removed, or a directory in it was declined, so there is no
    /// question about this one. After a file that was declined there is.
    kept: Option<Problem>,
}

enum Visit {
    /// It is gone, or a file that the user keeps.
    Removed,
    Kept(Problem),
    Descend(File, Box<Level>),
}

/// Below the operand, address an entry by name in its open parent.
fn entry<'a>(parent: Option<&'a File>, path: &'a Path, operand: &'a Path) -> Entry<'a> {
    let name = match parent {
        Some(_) => Path::new(path.file_name().unwrap_or_default()),
        None => operand,
    };
    Entry { parent, name }
}

fn id(status: &Status) -> (u64, u64) {
    (status.st_dev, status.st_ino)
}

/// What the root directory is known by.
pub fn root() -> io::Result<(u64, u64)> {
    let root = fs::metadata("/")?;
    Ok((root.dev(), root.ino()))
}

/// There is nothing to remove, which -f does not mind.
fn absent(e: &io::Error) -> bool {
    use io::ErrorKind::*;
    matches!(e.kind(), NotFound | NotADirectory)
}

/// What a file that is not a regular file, a directory, or a link is called in the question.
fn special(mode: u32) -> Option<&'static str> {
    match mode & bu_sys::S_IFMT {
        bu_sys::S_IFIFO => Some("fifo"),
        bu_sys::S_IFSOCK => Some("socket"),
        bu_sys::S_IFBLK => Some("block special file"),
        bu_sys::S_IFCHR => Some("character special file"),
        _ => None,
    }
}

/// Remove a name in an open directory, and the tree below it, without a word. Nothing that is
/// mounted there loses a file, also not when it is mounted from the same device: a directory is
/// left alone unless it is reached by the mount of `parent`. A program that goes on making files
/// does not hold this up for longer than `time`, and neither does a directory with many. The answer is whether nothing is left.
pub fn within(time: Duration, parent: &File, name: &OsStr) -> bool {
    struct Quietly {
        end: Instant,
        mount: u64,
    }
    impl Host for Quietly {
        type End = ();
        fn goes_on(&mut self) -> Result<(), ()> {
            if Instant::now() < self.end { Ok(()) } else { Err(()) }
        }
        fn failed(&mut self, _: &Path, _: &Problem) {}
        fn enters(&mut self, directory: &File) -> io::Result<bool> {
            Ok(bu_sys::mount_of(directory)? == Some(self.mount))
        }
        fn lists(&mut self, directory: &File) -> io::Result<Vec<Child>> {
            bu_sys::children_while(directory, || Instant::now() < self.end)
        }
    }
    // Without an answer nothing goes.
    let Ok(Some(mount)) = bu_sys::mount_of(parent) else {
        return false;
    };
    let mut remover = Remover {
        host: Quietly { end: Instant::now() + time, mount },
        ask: "force",
        guard: false,
        recursive: true,
        dir: true,
        one_file_system: true,
        keeps_mounts: true,
        through_links: false,
        root: None,
    };
    let name = Path::new(name);
    let _ = remover.tree(name, Some(parent), name, false);
    Entry { parent: Some(parent), name }.status().is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
}

fn quote(p: &Path) -> bu_quote::Quoted {
    bu_quote::diagnostic(p)
}

impl<H: Host> Remover<H> {
    /// Remove what an operand names. One that ends with `.` or `..` stays with all that is in it.
    pub fn operand(&mut self, operand: &OsStr) -> Result<(), H::End> {
        let whole = Path::new(operand);
        let bytes = operand.as_bytes();
        let end = bytes
            .iter()
            .rposition(|&b| b != b'/')
            .map_or(bytes.len(), |i| i + 1);
        let path = Path::new(OsStr::from_bytes(&bytes[..end]));
        // Messages keep one of the slashes at the end.
        let shown = Path::new(OsStr::from_bytes(&bytes[..bytes.len().min(end + 1)]));
        // A link with a slash stands for the directory that it leads to.
        let mut through = None;
        let dots = matches!(
            path.as_os_str().as_bytes().rsplit(|&b| b == b'/').next(),
            Some(b"." | b"..")
        );
        if (dots || end < bytes.len()) && !self.recursive && !self.dir && whole.is_dir() {
            let error = io::Error::from(io::ErrorKind::IsADirectory);
            self.host.failed(whole, &error.into());
            return Ok(());
        }
        if dots {
            let has_files = || fs::read_dir(whole).is_ok_and(|mut names| names.next().is_some());
            match fs::symlink_metadata(whole) {
                Err(e) if self.ask == "force" && absent(&e) => (),
                Err(e) => self.host.failed(shown, &e.into()),
                Ok(_) if !self.recursive && has_files() => {
                    let error = io::Error::from(io::ErrorKind::DirectoryNotEmpty);
                    self.host.failed(shown, &error.into());
                }
                Ok(_) => self.host.failed(whole, &Problem::Dots),
            }
            return Ok(());
        }
        if end < bytes.len() {
            let leads = |path: &Path| fs::metadata(path).is_ok_and(|m| m.is_dir());
            let error = match fs::symlink_metadata(path) {
                Ok(m) if m.is_dir() => None,
                Ok(m) if m.is_symlink() && self.through_links && leads(path) => {
                    through = Some(path.join("."));
                    None
                }
                Ok(_) => Some(io::ErrorKind::NotADirectory.into()),
                Err(e) => Some(e),
            };
            if let Some(e) = error {
                if !(self.ask == "force" && absent(&e)) {
                    self.host.failed(shown, &e.into());
                }
                return Ok(());
            }
        }
        if self.keeps_mounts && self.recursive && path.file_name().is_some() {
            let parent = path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            if let Ok(m) = through.as_deref().unwrap_or(path).symlink_metadata() {
                if !parent.metadata().is_ok_and(|p| p.dev() == m.dev()) {
                    self.host.failed(shown, &Problem::Mount);
                    return Ok(());
                }
            }
        }
        self.tree(shown, None, through.as_deref().unwrap_or(path), through.is_some())
    }

    fn asks(&self) -> bool {
        H::ASKS && (self.ask == "always" || self.guard)
    }

    /// Depth first, with names in byte order. Only the deepest directory is
    /// open. Its parent is reached through dot-dot and must be the directory
    /// that was read before, or the rest of the operand is left alone.
    ///
    /// `shown` is the operand's name in messages, and `operand` the one for the system, or
    /// both are a name in `base`.
    /// The directory that a link leads to loses its contents, and stays.
    fn tree(&mut self, shown: &Path, base: Option<&File>, operand: &Path, through_link: bool) -> Result<(), H::End> {
        let mut ancestors = HashSet::new();
        let mut levels: Vec<Level> = Vec::new();
        let mut open = None;
        let mut path = shown.to_owned();
        let mut kind = 0;
        loop {
            self.host.goes_on()?;
            let at = entry(open.as_ref().or(base), &path, operand);
            let stays = through_link && levels.is_empty();
            // To look at each file takes longer than to read the directory.
            // Only questions and the check of the device need more than its kind.
            let is_enough =
                !matches!(kind, 0 | bu_sys::S_IFDIR) && !(self.asks() || self.one_file_system);
            let visit = if is_enough {
                let status = Status {
                    st_mode: kind as _,
                    ..Default::default()
                };
                self.remove(at, &path, &status, stays)
                    .map(|_| Visit::Removed)
            } else {
                self.visit(at, &path, &levels, &ancestors, stays)
            };
            let mut kept = match visit {
                Ok(Visit::Removed) => None,
                Ok(Visit::Kept(why)) => {
                    self.host.stays(&path, &why);
                    Some(why)
                }
                Ok(Visit::Descend(dir, level)) => {
                    open = Some(dir);
                    ancestors.insert(id(&level.status));
                    levels.push(*level);
                    None
                }
                Err(why) => {
                    self.host.failed(&path, &why);
                    Some(why)
                }
            };
            loop {
                let Some(level) = levels.last_mut() else {
                    return Ok(());
                };
                if path.as_os_str().len() > level.path_len {
                    path.pop();
                    if path.as_os_str().len() < level.path_len {
                        path.push("");
                    }
                }
                level.kept = kept.or(level.kept.take());
                if let Some(child) = level.children.next() {
                    path.push(child.name);
                    kind = child.kind;
                    break;
                }
                let Some(done) = levels.pop() else {
                    return Ok(());
                };
                ancestors.remove(&id(&done.status));
                if let Some(parent) = levels.last() {
                    let up = Entry {
                        parent: open.as_ref(),
                        name: Path::new(".."),
                    };
                    let reached = up.open_directory().and_then(|dir| {
                        bu_walk::verify_directory(&dir, id(&parent.status)).map(|()| dir)
                    });
                    match reached {
                        Ok(dir) => open = Some(dir),
                        Err(e) => {
                            self.host.failed(&path, &e.into());
                            return Ok(());
                        }
                    }
                } else {
                    open = None;
                }
                let stays = through_link && levels.is_empty();
                let at = entry(open.as_ref().or(base), &path, operand);
                kept = match done.kept {
                    Some(why) => {
                        self.host.stays(&path, &why);
                        Some(why)
                    }
                    None => match self.remove(at, &path, &done.status, stays) {
                        Ok(_) => None,
                        Err(why) => {
                            self.host.failed(&path, &why);
                            Some(why)
                        }
                    },
                };
            }
        }
    }

    fn visit(
        &mut self,
        at: Entry,
        path: &Path,
        levels: &[Level],
        ancestors: &HashSet<(u64, u64)>,
        stays: bool,
    ) -> Result<Visit, Problem> {
        let status = match at.status() {
            Ok(status) => status,
            Err(e) if self.ask == "force" && absent(&e) => return Ok(Visit::Removed),
            Err(e) => return Err(e.into()),
        };
        if Some(id(&status)) == self.root {
            return Err(Problem::Root);
        }
        if self.one_file_system
            && levels
                .first()
                .is_some_and(|top| top.status.st_dev != status.st_dev)
        {
            return Err(Problem::Device);
        }
        let mut contents = None;
        if status.is_dir() {
            if ancestors.contains(&id(&status)) {
                return Err(Problem::Cycle);
            }
            if !self.recursive && !self.dir {
                return Err(io::Error::from(io::ErrorKind::IsADirectory).into());
            }
            // The system is not asked to remove a directory that stays, so see if it is empty.
            // Nor is there a question about one that it would not remove.
            if self.recursive || stays || self.asks() {
                let dir = match at.open_directory() {
                    Ok(dir) => dir,
                    Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                        // rmdir itself checks emptiness without reading children.
                        if self.asks() && (self.ask == "always" || !at.is_writable()) {
                            if self.recursive {
                                return Err(e.into());
                            }
                            let q = quote(path);
                            let question = format!("attempt removal of inaccessible directory {q}");
                            if !self.host.confirms(question) {
                                return Ok(Visit::Kept(Problem::Declined));
                            }
                        }
                        return self
                            .take_away(at, path, &status, stays)
                            .map(|()| Visit::Removed)
                            .map_err(|_| e.into());
                    }
                    Err(e) => return Err(e.into()),
                };
                bu_walk::verify_directory(&dir, id(&status))?;
                if !self.host.enters(&dir)? {
                    return Err(Problem::Device);
                }
                let children = self.host.lists(&dir)?;
                if !self.recursive && !children.is_empty() {
                    return Err(io::Error::from(io::ErrorKind::DirectoryNotEmpty).into());
                }
                contents = (!children.is_empty()).then_some((dir, children));
            }
        }
        let Some((dir, children)) = contents else {
            let removed = self.remove(at, path, &status, stays)?;
            return Ok(match removed || !status.is_dir() {
                true => Visit::Removed,
                false => Visit::Kept(Problem::Declined),
            });
        };
        if self.asks() {
            let protected = !at.is_writable();
            let prefix = if protected { "write-protected " } else { "" };
            if (self.ask == "always" || protected)
                && !self
                    .host
                    .confirms(format!("descend into {prefix}directory {}", quote(path)))
            {
                return Ok(Visit::Kept(Problem::Declined));
            }
        }
        // Without search permission neither the entries nor dot-dot can be reached.
        let here = Entry {
            parent: Some(&dir),
            name: Path::new("."),
        };
        if let Err(e) = here.status() {
            let why = e.into();
            for child in children {
                self.host.failed(&path.join(child.name), &why);
            }
            return Ok(Visit::Kept(why));
        }
        let level = Level {
            path_len: path.as_os_str().len(),
            status,
            children: children.into_iter(),
            kept: None,
        };
        Ok(Visit::Descend(dir, Box::new(level)))
    }

    /// Returns false if the user declined.
    fn remove(
        &mut self,
        at: Entry,
        path: &Path,
        status: &Status,
        stays: bool,
    ) -> Result<bool, Problem> {
        if self.asks() {
            let protected = !status.is_symlink() && !at.is_writable();
            if self.ask == "always" || protected {
                let kind = if status.is_dir() {
                    "directory"
                } else if status.is_symlink() {
                    "symbolic link"
                } else if let Some(kind) = special(status.st_mode as u32) {
                    kind
                } else if status.st_size == 0 {
                    "regular empty file"
                } else {
                    "regular file"
                };
                let prefix = if protected { "write-protected " } else { "" };
                let question = format!("remove {prefix}{kind} {}", quote(path));
                if !self.host.confirms(question) {
                    return Ok(false);
                }
            }
        }
        self.take_away(at, path, status, stays).map(|()| true)
    }

    /// The system does not remove a directory by a link to it, which is what `stays` tells.
    fn take_away(
        &mut self,
        at: Entry,
        path: &Path,
        status: &Status,
        stays: bool,
    ) -> Result<(), Problem> {
        let directory = status.is_dir();
        if stays && self.ask == "force" {
            return Ok(());
        }
        if stays {
            return Err(io::Error::from(io::ErrorKind::NotADirectory).into());
        }
        match at.remove(directory) {
            Err(e) if self.ask == "force" && e.kind() == io::ErrorKind::NotFound => return Ok(()),
            result => result?,
        }
        self.host.removed(path, directory);
        Ok(())
    }
}
