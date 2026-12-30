//! A walk through trees by many threads, without what the rules say to ignore.
use super::rules::{Level, Rules, Seen, Which};
use bu_sys::{visit_names, Entry};
use std::{
    ffi::OsStr,
    fmt,
    fs::File,
    io,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Condvar, Mutex,
    },
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    File,
    Folder,
    Link,
    Other,
}

const FMT: u32 = 0o170000;

impl Kind {
    pub fn of(mode: u32) -> Self {
        match mode & FMT {
            0o100000 => Self::File,
            0o040000 => Self::Folder,
            0o120000 => Self::Link,
            _ => Self::Other,
        }
    }
}

/// Something in a tree.
pub struct Found<'a> {
    /// The open folder that it is in. None for what the user named, which is found by its path.
    pub dir: Option<&'a File>,
    /// As the user named the tree, and from there on.
    pub path: &'a [u8],
    /// Where its name starts.
    pub name: usize,
    pub kind: Kind,
    /// It is a link, and KIND says what that leads to.
    pub link: bool,
    pub depth: usize,
}

impl Found<'_> {
    pub fn name(&self) -> &OsStr {
        OsStr::from_bytes(&self.path[self.name..])
    }
    /// It is standard input, which the user named `-`.
    pub fn is_input(&self) -> bool {
        self.depth == 0 && self.kind == Kind::File && self.path == b"-"
    }
    /// Where it is. Whoever looks at it does so with this, and never by its path.
    pub fn entry(&self) -> Entry<'_> {
        Entry {
            parent: self.dir,
            name: Path::new(match self.dir {
                Some(_) => self.name(),
                None => OsStr::from_bytes(self.path),
            }),
        }
    }
    /// Open it for reading.
    pub fn open(&self) -> io::Result<File> {
        self.entry().open_read(true, false)
    }
}

/// The folder that NAMES lead to from the open one, by one after the other: each is looked for
/// in the folder above it, and the whole path can be longer than the system takes.
fn descend(mut dir: Arc<File>, names: &[u8], follow: bool) -> io::Result<Arc<File>> {
    for name in names.split(|&b| b == b'/').filter(|name| !name.is_empty()) {
        let entry = Entry {
            parent: Some(&dir),
            name: Path::new(OsStr::from_bytes(name)),
        };
        dir = Arc::new(entry.open_read(follow, true)?);
    }
    Ok(dir)
}

/// Open the folder that the file at PATH is in, which a walk found DEPTH levels below its start.
pub fn folder_of(path: &[u8], depth: usize, follow: bool) -> io::Result<Arc<File>> {
    let mut names = path.len();
    let mut name = names;
    for i in 0..depth {
        names = path[..names.saturating_sub(1)].iter().rposition(|&b| b == b'/').map_or(0, |i| i + 1);
        name = if i == 0 { names } else { name };
    }
    let start = if names == 0 { b"." } else { &path[..names] };
    let start = Entry {
        parent: None,
        name: Path::new(OsStr::from_bytes(start)),
    };
    descend(Arc::new(start.open_read(true, true)?), &path[names..name], follow)
}

/// What to do next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    Go,
    /// Not into this folder.
    Pass,
    Stop,
}

#[derive(Debug)]
pub enum Trouble {
    Io(io::Error),
    /// A folder that was read before could not be opened again for what is in it.
    Lost(io::Error),
    /// A link leads to this folder, which it is in.
    Loop(Vec<u8>),
    /// Something else, in words, about no path of its own.
    Words(String),
    /// The same, about a file with rules in a folder above the tree.
    Above(String),
}

impl fmt::Display for Trouble {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) | Self::Lost(error) => error.fmt(f),
            Self::Loop(path) => write!(f, "points to an ancestor {}", String::from_utf8_lossy(path)),
            Self::Words(words) | Self::Above(words) => f.write_str(words),
        }
    }
}

/// What each thread does with what is found.
pub trait Visit: Send {
    fn found(&mut self, found: &Found) -> Next;
    fn trouble(&mut self, path: &[u8], trouble: Trouble);
    /// There is nothing to do for now.
    fn idle(&mut self) {}
}

/// Whether a file with this name is wanted, also if it is hidden. None if nothing says so.
pub type Wanted = Box<dyn Fn(&[u8]) -> Option<bool> + Sync + Send>;

/// What the walk leaves out and what it takes.
pub struct Walk {
    pub which: Which,
    pub hidden: bool,
    pub follow: bool,
    /// With FOLLOW, a link that leads nowhere is found as a link, whatever the rules say, and
    /// is no trouble.
    pub dangling: bool,
    pub one_system: bool,
    pub most: Option<usize>,
    /// Globs that the user gave, the last of which go first. They go before all else.
    pub globs: Vec<Rules>,
    /// They are about the paths from where the walk began, and not from the current folder.
    pub inside: bool,
    /// The root `-` is standard input, which is found as a file.
    pub input: bool,
    /// Some of them take names in, so that no other file is.
    pub only: bool,
    /// Files with rules that the user gave, the last of which goes first.
    pub files: Vec<Rules>,
    pub wanted: Option<Wanted>,
    /// In the order of the names, by one thread.
    pub sorted: bool,
}

/// The folders on the way to one, to find links that go around.
struct Way {
    id: (u64, u64),
    path: Vec<u8>,
    above: Option<Arc<Way>>,
}

/// What is known of all that is in a folder.
struct Place {
    path: Vec<u8>,
    /// What stands for the start of the tree at the front of a path.
    skip: usize,
    /// The current folder, with a slash at its end, which the user's own globs count from.
    home: Arc<[u8]>,
    depth: usize,
    level: Option<Arc<Level>>,
    way: Option<Arc<Way>>,
    device: u64,
    /// The folder itself or the last above it that stays open, and where the names below that
    /// start in the path. None above the start of the tree.
    near: Option<(Arc<File>, usize)>,
    /// No folder from this depth on stays open.
    deep: usize,
    /// The user's file for all repositories.
    global: Arc<Rules>,
}

impl Place {
    /// Its path without the slash at the end.
    fn shown(&self) -> &[u8] {
        self.path.strip_suffix(b"/").unwrap_or(&self.path)
    }

    fn open(&self, follow: bool) -> io::Result<Option<Arc<File>>> {
        let Some((near, at)) = &self.near else {
            return Ok(None);
        };
        descend(Arc::clone(near), &self.path[*at..], follow).map(Some)
    }
}

/// PATH from the current folder on, if it is spelled so.
pub fn from_here(mut path: &[u8]) -> &[u8] {
    while let Some(rest) = path.strip_prefix(b"./") {
        path = rest;
    }
    path
}

/// The same, also for a path from the root. HOME is the current folder, with a slash at its end.
pub fn below<'a>(path: &'a [u8], home: &[u8]) -> &'a [u8] {
    match path.strip_prefix(home) {
        _ if home.strip_suffix(b"/") == Some(path) => b"",
        Some(rest) => rest,
        None => from_here(path),
    }
}

struct Child {
    name: Vec<u8>,
    kind: Kind,
    link: bool,
}

enum Job {
    /// A path that the user named.
    Root(Vec<u8>),
    /// A folder to read.
    Folder(Arc<Place>, Box<Child>),
    Files(Arc<Place>, Vec<Child>),
}

/// What holds for all roots.
struct Setting {
    /// The current folder.
    home: Option<PathBuf>,
    deep: usize,
}

struct Queue {
    jobs: Mutex<(Vec<Job>, usize)>,
    ready: Condvar,
    stop: AtomicBool,
}

/// As many files are one job.
const BATCH: usize = 64;
/// All threads together keep about as many folders open, if that is a quarter of what they may.
const OPEN: usize = 96;

fn most_open() -> usize {
    let most = bu_sys::shell::limit(bu_sys::shell::Limit::Files).map(|limits| limits[0]);
    most.ok().flatten().map_or(OPEN, |most| OPEN.min(most as usize / 4))
}

impl Walk {
    /// Go through the trees at ROOTS with the VISITORS, each on a thread of its own.
    pub fn run<V: Visit>(&self, roots: &[Vec<u8>], mut visitors: Vec<V>) -> Vec<V> {
        let stop = AtomicBool::new(false);
        let mut jobs: Vec<Job> = roots.iter().rev().map(|root| Job::Root(root.clone())).collect();
        let threads = visitors.len().max(1);
        let alone = self.sorted || threads == 1;
        let Some(first) = visitors.first_mut() else {
            return visitors;
        };
        let setting = Setting {
            home: std::env::current_dir().ok(),
            deep: (most_open() / threads).clamp(1, 24),
        };
        if alone {
            let mut later = Vec::new();
            while let Some(job) = jobs.pop() {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                self.work(job, &setting, first, &mut later, &stop);
                while let Some(job) = later.pop() {
                    jobs.push(job);
                }
            }
            return visitors;
        }
        let queue = Queue {
            jobs: Mutex::new((jobs, 0)),
            ready: Condvar::new(),
            stop,
        };
        let mut all = visitors.iter_mut();
        let own = all.next();
        std::thread::scope(|scope| {
            for visitor in all {
                let (queue, setting) = (&queue, &setting);
                let work = move || self.worker(queue, setting, visitor);
                // Those that could start do it all, and be it this one alone.
                if std::thread::Builder::new().spawn_scoped(scope, work).is_err() {
                    break;
                }
            }
            if let Some(visitor) = own {
                self.worker(&queue, &setting, visitor);
            }
        });
        visitors
    }

    fn worker<V: Visit>(&self, queue: &Queue, setting: &Setting, visitor: &mut V) {
        let mut later = Vec::new();
        let Ok(mut state) = queue.jobs.lock() else {
            return;
        };
        loop {
            let done = queue.stop.load(Ordering::Relaxed) || state.0.is_empty() && state.1 == 0;
            if done {
                queue.ready.notify_all();
                return;
            }
            let Some(job) = state.0.pop() else {
                visitor.idle();
                match queue.ready.wait(state) {
                    Ok(next) => state = next,
                    Err(_) => return,
                }
                continue;
            };
            state.1 += 1;
            drop(state);
            self.work(job, setting, visitor, &mut later, &queue.stop);
            match queue.jobs.lock() {
                Ok(next) => state = next,
                Err(_) => return,
            }
            state.1 -= 1;
            let more = later.len();
            state.0.append(&mut later);
            if more > 1 {
                queue.ready.notify_all();
            } else if more == 1 {
                queue.ready.notify_one();
            }
        }
    }

    fn start<V: Visit>(
        &self,
        root: &[u8],
        setting: &Setting,
        visitor: &mut V,
        stop: &AtomicBool,
    ) -> Option<Job> {
        let home = setting.home.as_deref();
        let named = if root.is_empty() { b"." } else { root };
        let path = Path::new(OsStr::from_bytes(named));
        let found = |kind| Found {
            dir: None,
            path: root,
            name: 0,
            kind,
            link: false,
            depth: 0,
        };
        if self.input && root == b"-" {
            if visitor.found(&found(Kind::File)) == Next::Stop {
                stop.store(true, Ordering::Relaxed);
            }
            return None;
        }
        let data = match std::fs::metadata(path) {
            Ok(data) => data,
            Err(error) => {
                visitor.trouble(named, Trouble::Io(error));
                return None;
            }
        };
        let kind = Kind::of(data.mode());
        match visitor.found(&found(kind)) {
            Next::Stop => stop.store(true, Ordering::Relaxed),
            Next::Go if kind == Kind::Folder && self.most != Some(0) => {
                // What is above counts by its real names.
                let full = match (path.is_absolute(), home) {
                    (false, Some(home)) if named == b"." => Some(home.to_path_buf()),
                    _ => path.canonicalize().ok(),
                };
                let mut say = |words| visitor.trouble(b"", Trouble::Above(words));
                let level = full.and_then(|full| Level::parents(&full, &self.which, &mut say));
                let mut global = Rules::default();
                if self.which.global {
                    let text = super::rules::global().and_then(|path| std::fs::read(path).ok());
                    global = Rules::read(&text.unwrap_or_default(), self.which.icase).0;
                }
                let mut here = home.map_or(Vec::new(), |home| home.as_os_str().as_bytes().to_vec());
                if !here.ends_with(b"/") {
                    here.push(b'/');
                }
                let slash = !root.is_empty() && !root.ends_with(b"/");
                let place = Place {
                    path: Vec::new(),
                    skip: root.len() + usize::from(slash),
                    home: here.into(),
                    depth: 0,
                    level,
                    way: None,
                    device: data.dev(),
                    near: None,
                    deep: setting.deep,
                    global: Arc::new(global),
                };
                return Some(Job::Folder(
                    Arc::new(place),
                    Box::new(Child {
                        name: root.to_vec(),
                        kind,
                        link: false,
                    }),
                ));
            }
            _ => {}
        }
        None
    }

    fn work<V: Visit>(
        &self,
        job: Job,
        setting: &Setting,
        visitor: &mut V,
        later: &mut Vec<Job>,
        stop: &AtomicBool,
    ) {
        match job {
            Job::Root(root) => later.extend(self.start(&root, setting, visitor, stop)),
            Job::Folder(place, child) => self.folder(place, *child, visitor, later, stop),
            Job::Files(place, files) => {
                let dir = match place.open(self.follow) {
                    Ok(dir) => dir,
                    Err(error) => return visitor.trouble(place.shown(), Trouble::Lost(error)),
                };
                let mut path = place.path.clone();
                for child in files {
                    if stop.load(Ordering::Relaxed) {
                        return;
                    }
                    self.visit(dir.as_deref(), &place, &child, &mut path, visitor, stop);
                }
            }
        }
    }

    /// Show a child of PLACE to the visitor. PATH is that of the place, before and after.
    fn visit<V: Visit>(
        &self,
        dir: Option<&File>,
        place: &Place,
        child: &Child,
        path: &mut Vec<u8>,
        visitor: &mut V,
        stop: &AtomicBool,
    ) -> Next {
        let name = path.len();
        path.extend_from_slice(&child.name);
        let next = visitor.found(&Found {
            dir,
            path,
            name,
            kind: child.kind,
            link: child.link,
            depth: place.depth + 1,
        });
        path.truncate(name);
        if next == Next::Stop {
            stop.store(true, Ordering::Relaxed);
        }
        next
    }

    fn folder<V: Visit>(
        &self,
        outer: Arc<Place>,
        child: Child,
        visitor: &mut V,
        later: &mut Vec<Job>,
        stop: &AtomicBool,
    ) {
        let start = outer.path.is_empty() && outer.depth == 0 && outer.skip >= child.name.len();
        let mut path = [&outer.path[..], &child.name].concat();
        let own = path.clone();
        let named = match own.is_empty() {
            true => Path::new("."),
            false => Path::new(OsStr::from_bytes(&own)),
        };
        let parent = match outer.open(self.follow) {
            Ok(parent) => parent,
            Err(error) => return visitor.trouble(outer.shown(), Trouble::Lost(error)),
        };
        let at = Entry {
            parent: parent.as_deref(),
            name: match &parent {
                Some(_) => Path::new(OsStr::from_bytes(&child.name)),
                None => named,
            },
        };
        let follow = child.link || parent.is_none() || start;
        let opened = at.open_read(follow, true);
        let file = match opened {
            Ok(file) => Arc::new(file),
            Err(error) => return visitor.trouble(&own, Trouble::Io(error)),
        };
        drop(parent);
        if !path.is_empty() && !path.ends_with(b"/") {
            path.push(b'/');
        }
        let mut way = None;
        if self.follow || self.one_system {
            let Ok(data) = file.metadata() else {
                return;
            };
            if self.one_system && data.dev() != outer.device {
                return;
            }
            if self.follow {
                let id = (data.dev(), data.ino());
                way = Some(Arc::new(Way {
                    id,
                    path: own.clone(),
                    above: outer.way.clone(),
                }));
            }
        }
        let mut all: Vec<Child> = Vec::new();
        let mut seen = Seen::default();
        let read = visit_names(&file, |name, mode, _| {
            seen.note(name, &self.which);
            let name = name.as_bytes();
            if name != b"." && name != b".." {
                all.push(Child {
                    name: name.to_vec(),
                    kind: Kind::of(mode),
                    link: mode == 0,
                });
            }
            Ok(true)
        });
        if let Err(error) = read {
            visitor.trouble(&own, Trouble::Io(error));
        }
        let mut say = |words| visitor.trouble(b"", Trouble::Words(words));
        let base = path.len() - outer.skip.min(path.len());
        // A tree without a name is the current folder, and messages say so.
        let place;
        let named = match outer.skip {
            0 if !own.is_empty() => {
                place = Path::new(".").join(named);
                &place
            }
            _ => named,
        };
        let dir = (&*file, named);
        let level = Level::below(outer.level.as_ref(), dir, base, seen, &self.which, &mut say);
        let depth = outer.depth + usize::from(!start);
        let place = Arc::new(Place {
            near: match depth < outer.deep {
                true => Some((Arc::clone(&file), path.len())),
                false => outer.near.clone(),
            },
            path,
            skip: outer.skip,
            home: Arc::clone(&outer.home),
            depth,
            level,
            way,
            device: outer.device,
            deep: outer.deep,
            global: Arc::clone(&outer.global),
        });
        let mut path = place.path.clone();
        all.retain_mut(|child| self.takes(&file, &place, child, &mut path, visitor));
        if self.sorted {
            all.sort_by(|a, b| a.name.cmp(&b.name));
        }
        let into = self.most.is_none_or(|most| place.depth + 1 < most);
        let mut files = Vec::new();
        for child in all {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            if child.kind == Kind::Folder {
                if self.sorted && !files.is_empty() {
                    let files = std::mem::take(&mut files);
                    later.push(Job::Files(Arc::clone(&place), files));
                }
                let next = match self.sorted {
                    // It shows itself when its turn comes.
                    true => Next::Go,
                    false => self.visit(Some(&file), &place, &child, &mut path, visitor, stop),
                };
                if self.sorted {
                    later.push(Job::Files(Arc::clone(&place), vec![Child {
                        name: child.name.clone(),
                        ..child
                    }]));
                }
                if next == Next::Go && into {
                    later.push(Job::Folder(Arc::clone(&place), Box::new(child)));
                }
            } else {
                files.push(child);
                if files.len() == BATCH {
                    let files = std::mem::take(&mut files);
                    later.push(Job::Files(Arc::clone(&place), files));
                }
            }
        }
        if self.sorted {
            if !files.is_empty() {
                later.push(Job::Files(place, files));
            }
            return;
        }
        for child in &files {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            self.visit(Some(&file), &place, child, &mut path, visitor, stop);
        }
    }

    /// Whether the walk takes CHILD in, whose kind this settles.
    fn takes<V: Visit>(
        &self,
        dir: &File,
        place: &Place,
        child: &mut Child,
        path: &mut Vec<u8>,
        visitor: &mut V,
    ) -> bool {
        let name = path.len();
        path.extend_from_slice(&child.name);
        let entry = Entry {
            parent: Some(dir),
            name: Path::new(OsStr::from_bytes(&child.name)),
        };
        // The file system left the kind out.
        if std::mem::take(&mut child.link) {
            if let Ok(status) = entry.status() {
                child.kind = Kind::of(status.st_mode);
            }
        }
        let is_link = child.kind == Kind::Link;
        if is_link && self.follow {
            match entry.status_through() {
                Ok(status) => {
                    (child.kind, child.link) = (Kind::of(status.st_mode), true);
                    let id = (status.st_dev, status.st_ino);
                    let mut above = place.way.as_deref();
                    while let Some(one) = above {
                        if one.id == id {
                            visitor.trouble(path, Trouble::Loop(one.path.clone()));
                            path.truncate(name);
                            return false;
                        }
                        above = one.above.as_deref();
                    }
                }
                Err(error) if self.dangling && error.kind() == io::ErrorKind::NotFound => {
                    path.truncate(name);
                    return true;
                }
                Err(error) => {
                    visitor.trouble(path, Trouble::Io(error));
                    path.truncate(name);
                    return false;
                }
            }
        }
        let takes = self.allows(place, path, name, child.kind);
        path.truncate(name);
        takes
    }

    fn allows(&self, place: &Place, path: &[u8], name: usize, kind: Kind) -> bool {
        let folder = kind == Kind::Folder;
        let hidden = !self.hidden && path[name] == b'.';
        let skip = place.skip.min(name);
        let (rest, at) = (&path[skip..], name - skip);
        let own = from_here(path);
        let own_at = name - (path.len() - own.len()).min(name);
        // These say what is wanted, and `!` stands before what is not.
        let mut globs = self.globs.iter().rev();
        let (text, text_at) = match self.inside || self.globs.is_empty() {
            true => (rest, at),
            false => {
                let text = below(path, &place.home);
                (text, name.saturating_sub(path.len() - text.len()))
            }
        };
        match globs.find_map(|rules| rules.ignores(text, text_at, folder)) {
            Some(wanted) => return wanted,
            None if self.only && !folder => return false,
            None => {}
        }
        let level = place.level.as_deref();
        let mut verdict = level.and_then(|level| level.ignores(rest, at, folder, &self.which));
        let inside = !self.which.repository || level.is_some_and(Level::within);
        if verdict.is_none() && inside {
            verdict = place.global.ignores(own, own_at, folder);
        }
        if verdict.is_none() {
            let mut files = self.files.iter().rev();
            verdict = files.find_map(|rules| rules.ignores(own, own_at, folder));
        }
        if verdict == Some(true) {
            return false;
        }
        if !folder {
            if let Some(wanted) = &self.wanted {
                if let Some(wanted) = wanted(&path[name..]) {
                    return wanted;
                }
            }
        }
        !hidden || verdict == Some(false)
    }
}
