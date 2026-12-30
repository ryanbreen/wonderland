//! Reads a folder with all that is in it. Each name is looked up in the folder that is open, so
//! that a path can be longer than the system takes, and no link is followed.
use crate::{
    item::{
        Extended, Item, Sink, DIRECTORY, ERROR, EXCLUDED, KERNEL_SYSTEM, OTHER_SYSTEM, SPECIAL,
    },
    watch::{Stop, Watch},
};
use bu_sys::{Entry, Status};
use std::{
    ffi::OsStr,
    fs::{self, File},
    io::{self, Read},
    os::{
        fd::AsFd,
        unix::{ffi::OsStrExt, fs::MetadataExt},
    },
    path::{Path, PathBuf},
};

/// As many folders are open at once. The ones above them are found again through dot-dot.
pub const OPEN: usize = 64;

#[derive(Clone, Default)]
pub struct Options {
    pub extended: bool,
    pub one_file_system: bool,
    pub follow: bool,
    pub exclude_caches: bool,
    pub exclude_kernfs: bool,
    pub patterns: Vec<Pattern>,
    /// The file that an export is written to for now, by device and inode. It is not listed.
    pub own: Option<(u64, u64)>,
}

#[derive(Clone)]
pub struct Pattern {
    text: Vec<u8>,
    /// It has nothing but its own characters.
    plain: bool,
}
impl Pattern {
    pub fn new(text: &[u8]) -> Self {
        Self {
            text: text.to_owned(),
            plain: !text.iter().any(|b| matches!(b, b'*' | b'?' | b'[' | b'\\')),
        }
    }
    /// It fits a whole path, or the end of it that follows any slash.
    fn fits(&self, path: &[u8]) -> bool {
        if !self.plain {
            return bu_walk::matches_path_suffix(&self.text, path, || None);
        }
        let before = path.strip_suffix(&self.text[..]);
        before.is_some_and(|before| before.is_empty() || before.ends_with(b"/"))
    }
}

/// The folder that is scanned. It stays open, so that no new folder gets its number and is taken
/// for it.
pub struct Top {
    pub path: PathBuf,
    folder: File,
}
impl Top {
    pub fn open(path: &Path) -> Result<Self, String> {
        let failed = |what: &str, e: io::Error| format!("{what}: {}", bu_diag::file_error(&e));
        let path = match path.as_os_str().is_empty() {
            true => Path::new("."),
            false => path,
        };
        let path = fs::canonicalize(path).map_err(|e| failed("Error obtaining full path", e))?;
        let at = Entry {
            parent: None,
            name: &path,
        };
        let folder = at.open_directory();
        let folder = folder.map_err(|e| failed("Error changing directory", e))?;
        Ok(Self { path, folder })
    }
    /// The folder that the path leads to now, which has to be the one that was scanned.
    pub fn again(&self) -> io::Result<File> {
        let at = Entry {
            parent: None,
            name: &self.path,
        };
        let folder = at.open_directory()?;
        let was = self.folder.metadata()?;
        verify(&folder, (was.dev(), was.ino()))?;
        Ok(folder)
    }
}

/// What a scan could not do.
#[derive(Debug, Default)]
pub struct Report {
    /// The folders that were not read whole, and the files that nobody could look at. What was
    /// deleted in the meantime is none of them.
    pub lost: u64,
    /// Why the item that was asked for, with all others in it, was not read whole.
    pub error: Option<String>,
}

/// The names of the folders that are open, in one piece of memory.
#[derive(Default)]
struct Names {
    list: Vec<Name>,
    text: Vec<u8>,
}
struct Name {
    inode: u64,
    at: usize,
    len: u16,
}

struct Level {
    folder: Option<File>,
    id: (u64, u64),
    names: usize,
    next: usize,
    text: usize,
    path: usize,
}

fn id(status: &Status) -> (u64, u64) {
    (status.st_dev, status.st_ino)
}

fn item<'a>(name: &'a [u8], status: &Status, options: &Options) -> Item<'a> {
    let special = !status.is_dir() && status.st_mode & bu_sys::S_IFMT != bu_sys::S_IFREG;
    Item {
        name,
        size: status.st_size.max(0) as u64,
        disk: (status.st_blocks.max(0) as u64).saturating_mul(512),
        device: status.st_dev,
        inode: status.st_ino,
        links: status.st_nlink,
        known_link: !status.is_dir() && status.st_nlink > 1,
        flags: match status.is_dir() {
            true => DIRECTORY,
            false if special => SPECIAL,
            false => 0,
        },
        extended: options.extended.then_some(Extended {
            mtime: status.st_mtime,
            uid: status.st_uid,
            gid: status.st_gid,
            mode: status.st_mode,
        }),
    }
}

/// The tag that says what is a cache: <https://bford.info/cachedir/>.
fn is_cache(folder: &File) -> bool {
    const TAG: &[u8] = b"Signature: 8a477f597d28d172789f06886806bc55";
    let at = Entry {
        parent: Some(folder),
        name: Path::new("CACHEDIR.TAG"),
    };
    // It can be a link that somebody made to a device, which can do something when it is opened.
    let look = bu_sys::Found::open(at, true).and_then(|there| there.look());
    if !look.is_ok_and(|look| look.mode & bu_sys::S_IFMT == bu_sys::S_IFREG) {
        return false;
    }
    let mut start = Vec::new();
    let read = at.open_read(true, false).and_then(|file| {
        // By now it can be a pipe, which could wait forever.
        match file.metadata()?.is_file() {
            true => file.take(TAG.len() as u64).read_to_end(&mut start),
            false => Ok(0),
        }
    });
    read.is_ok() && start == TAG
}

/// The file systems that ncdu(1) lists for --exclude-kernfs, by the numbers in statfs(2).
fn is_of_the_kernel(folder: &File) -> bool {
    const KINDS: [u32; 12] = [
        0x4249_4e4d, // binfmt_misc
        0xcafe_4a11, // bpf
        0x0027_e0eb, // cgroup
        0x6367_7270, // cgroup2
        0x6462_6720, // debugfs
        0x0000_1cd1, // devpts
        0x0000_9fa0, // proc
        0x6165_676c, // pstore
        0x7363_6673, // securityfs
        0xf97c_ff8c, // selinux
        0x6265_6572, // sysfs
        0x7472_6163, // tracefs
    ];
    cfg!(any(target_os = "linux", target_os = "breenix"))
        && bu_sys::fstatfs(folder.as_fd()).is_ok_and(|s| KINDS.contains(&(s.f_type as u32)))
}

pub struct Scan<'a> {
    options: &'a Options,
    sink: &'a mut dyn Sink,
    watch: &'a mut dyn Watch,
    names: Names,
    /// Room for the name of the item that is looked at.
    name: Vec<u8>,
    levels: Vec<Level>,
    path: Vec<u8>,
    device: u64,
    /// Whether the file systems seen so far are the kernel's.
    kernel: Vec<(u64, bool)>,
    report: Report,
    /// The first item is told.
    is_begun: bool,
}

/// Read a folder from the top.
pub fn scan(
    top: &Top,
    options: &Options,
    sink: &mut dyn Sink,
    watch: &mut dyn Watch,
) -> Result<Report, Stop> {
    let folder = top.folder.try_clone().map_err(Stop::Output)?;
    scan_open(folder, &top.path, options, sink, watch)
}
fn scan_open(
    folder: File,
    path: &Path,
    options: &Options,
    sink: &mut dyn Sink,
    watch: &mut dyn Watch,
) -> Result<Report, Stop> {
    let here = Entry {
        parent: Some(&folder),
        name: Path::new("."),
    };
    let status = here.status().map_err(|e| {
        Stop::Said(format!(
            "Error obtaining directory information: {}",
            bu_diag::file_error(&e)
        ))
    })?;
    let path = path.as_os_str().as_bytes();
    let mut scan = Scan::new(path, status.st_dev, options, sink, watch);
    scan.enter(path, folder, &status, false)?;
    scan.run()
}

/// Read one item below the top again. What keeps items out of a scan holds for this one as it
/// did the first time. `parent` is the folder that has it, with its path, and `device` that of
/// the top, for `-x`.
pub fn scan_item(
    (parent, path): (File, &[u8]),
    name: &[u8],
    device: u64,
    options: &Options,
    sink: &mut dyn Sink,
    watch: &mut dyn Watch,
) -> Result<Report, Stop> {
    let id = parent.metadata().map(|m| (m.dev(), m.ino()));
    let mut scan = Scan::new(path, device, options, sink, watch);
    scan.names.text.extend_from_slice(name);
    scan.names.list.push(Name {
        inode: 0,
        at: 0,
        len: name.len() as u16,
    });
    scan.levels.push(Level {
        folder: Some(parent),
        id: id.map_err(Stop::Output)?,
        names: 0,
        next: 0,
        text: 0,
        path: path.len(),
    });
    scan.run()
}

impl<'a> Scan<'a> {
    fn new(
        path: &[u8],
        device: u64,
        options: &'a Options,
        sink: &'a mut dyn Sink,
        watch: &'a mut dyn Watch,
    ) -> Self {
        Self {
            options,
            sink,
            watch,
            names: Names::default(),
            name: Vec::new(),
            levels: Vec::new(),
            path: path.to_owned(),
            device,
            kernel: Vec::new(),
            report: Report::default(),
            is_begun: false,
        }
    }

    fn run(mut self) -> Result<Report, Stop> {
        while let Some(level) = self.levels.last_mut() {
            if level.next == self.names.list.len() {
                self.leave()?;
                continue;
            }
            let Name { at, len, .. } = self.names.list[level.next];
            level.next += 1;
            let len = usize::from(len);
            self.path.truncate(level.path);
            if !self.path.ends_with(b"/") {
                self.path.push(b'/');
            }
            self.path.extend_from_slice(&self.names.text[at..][..len]);
            // The names move when a folder adds its own, so this one has a place for itself.
            let mut name = std::mem::take(&mut self.name);
            name.clear();
            name.extend_from_slice(&self.names.text[at..][..len]);
            let result = self.child(&name);
            self.name = name;
            result?;
        }
        Ok(self.report)
    }

    /// Something could not be read.
    fn fail(&mut self, what: &str, e: &io::Error) {
        self.watch.failed(&self.path);
        if !self.is_begun {
            self.report.error = Some(format!("{what}: {}", bu_diag::file_error(e)));
        }
        if !self.is_begun || e.kind() != io::ErrorKind::NotFound {
            self.report.lost += 1;
        }
    }

    fn put(&mut self, item: &Item) -> Result<(), Stop> {
        self.is_begun = true;
        self.watch.found(&self.path, item.disk)?;
        self.sink.item(item).map_err(Stop::Output)
    }

    fn child(&mut self, name: &[u8]) -> Result<(), Stop> {
        if self.options.patterns.iter().any(|p| p.fits(&self.path)) {
            return self.put(&Item {
                name,
                flags: EXCLUDED,
                ..Item::default()
            });
        }
        let lost = Item {
            name,
            flags: ERROR,
            device: self.levels.last().map_or(0, |l| l.id.0),
            ..Item::default()
        };
        let Some(folder) = self.levels.last().and_then(|l| l.folder.as_ref()) else {
            // Somebody has moved the folder that this one is in.
            self.fail("Error changing directory", &io::Error::other("moved"));
            return self.put(&lost);
        };
        let entry = Entry {
            parent: Some(folder),
            name: Path::new(OsStr::from_bytes(name)),
        };
        let mut status = match entry.status() {
            Ok(status) => status,
            Err(e) => {
                self.fail("Error obtaining file information", &e);
                return self.put(&lost);
            }
        };
        if self.options.own == Some(id(&status)) {
            return Ok(());
        }
        if self.options.one_file_system && status.st_dev != self.device {
            let folder = if status.is_dir() { DIRECTORY } else { 0 };
            let item = Item {
                name,
                device: status.st_dev,
                inode: status.st_ino,
                flags: OTHER_SYSTEM | folder,
                ..Item::default()
            };
            self.put(&item)?;
            return match folder {
                0 => Ok(()),
                _ => self.sink.leave().map_err(Stop::Output),
            };
        }
        if !status.is_dir() {
            let link = status.st_mode & bu_sys::S_IFMT == bu_sys::S_IFLNK;
            if link && self.options.follow {
                // A link to a folder, and one to nothing, count as themselves.
                if let Some(there) = self.target() {
                    status = there;
                }
            }
            return self.put(&item(name, &status, self.options));
        }
        match entry.open_directory() {
            Ok(folder) => self.enter(name, folder, &status, true),
            Err(e) => {
                self.fail("Error changing directory", &e);
                let mut item = item(name, &status, self.options);
                item.flags |= ERROR;
                self.put(&item)?;
                self.sink.leave().map_err(Stop::Output)
            }
        }
    }

    /// What the link at the path leads to, if that is a file.
    fn target(&self) -> Option<Status> {
        let there = fs::metadata(OsStr::from_bytes(&self.path)).ok()?;
        (!there.is_dir()).then(|| Status {
            st_dev: there.dev(),
            st_ino: there.ino(),
            st_mode: there.mode(),
            st_nlink: there.nlink(),
            st_uid: there.uid(),
            st_gid: there.gid(),
            st_size: there.size() as i64,
            st_blocks: there.blocks() as i64,
            st_mtime: there.mtime(),
            ..Status::default()
        })
    }

    fn is_kernel(&mut self, folder: &File, device: u64) -> bool {
        if let Some(&(_, is)) = self.kernel.iter().find(|k| k.0 == device) {
            return is;
        }
        let is = is_of_the_kernel(folder);
        self.kernel.push((device, is));
        is
    }

    fn enter(
        &mut self,
        name: &[u8],
        folder: File,
        status: &Status,
        below: bool,
    ) -> Result<(), Stop> {
        let mut item = item(name, status, self.options);
        if below && self.options.exclude_kernfs && self.is_kernel(&folder, status.st_dev) {
            let item = Item {
                name,
                device: status.st_dev,
                inode: status.st_ino,
                flags: DIRECTORY | KERNEL_SYSTEM,
                ..Item::default()
            };
            self.put(&item)?;
            return self.sink.leave().map_err(Stop::Output);
        }
        let Names { list, text } = &mut self.names;
        let (first, start) = (list.len(), text.len());
        let mut tagged = false;
        let read = bu_sys::visit_names(&folder, |name, _, inode| {
            let bytes = name.as_bytes();
            if bytes != b"." && bytes != b".." {
                tagged |= bytes == b"CACHEDIR.TAG";
                list.push(Name {
                    inode,
                    at: text.len(),
                    len: bytes.len() as u16,
                });
                text.extend_from_slice(bytes);
            }
            Ok(true)
        });
        // The disk has the files of a large folder in the order of their numbers.
        if list.len() - first > 10_000 {
            list[first..].sort_by_key(|name| name.inode);
        }
        if below && tagged && self.options.exclude_caches && is_cache(&folder) {
            self.names.list.truncate(first);
            self.names.text.truncate(start);
            let item = Item {
                name,
                device: status.st_dev,
                inode: status.st_ino,
                flags: DIRECTORY | EXCLUDED,
                ..Item::default()
            };
            self.put(&item)?;
            return self.sink.leave().map_err(Stop::Output);
        }
        if let Err(e) = read {
            self.fail("Error reading directory", &e);
            item.flags |= ERROR;
        }
        self.put(&item)?;
        self.levels.push(Level {
            folder: Some(folder),
            id: id(status),
            names: first,
            next: first,
            text: start,
            path: self.path.len(),
        });
        if let Some(far) = self.levels.len().checked_sub(OPEN + 1) {
            self.levels[far].folder = None;
        }
        Ok(())
    }

    fn leave(&mut self) -> Result<(), Stop> {
        let Some(done) = self.levels.pop() else {
            return Ok(());
        };
        self.names.list.truncate(done.names);
        self.names.text.truncate(done.text);
        if let Some(above) = self.levels.last_mut().filter(|l| l.folder.is_none()) {
            above.folder = done
                .folder
                .and_then(|folder| above_of(&folder, above.id).ok());
        }
        self.sink.leave().map_err(Stop::Output)
    }
}

/// The folder that holds this one, if it is still the one that it was.
pub fn above_of(folder: &File, id: (u64, u64)) -> io::Result<File> {
    let up = Entry {
        parent: Some(folder),
        name: Path::new(".."),
    };
    let above = up.open_directory()?;
    verify(&above, id)?;
    Ok(above)
}

pub fn verify(folder: &File, id: (u64, u64)) -> io::Result<()> {
    let same = bu_walk::verify_directory(folder, id);
    same.map_err(|_| io::Error::other("it is another folder now"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        tree::{Builder, Tree},
        watch::Quiet,
    };

    #[test]
    fn patterns_fit_the_end_of_a_path() {
        let path = b"/work/t/src/a.o";
        let fits = |text: &str| Pattern::new(text.as_bytes()).fits(path);
        for text in [
            "a.o",
            "src/a.o",
            "/work/t/src/a.o",
            "*.o",
            "s*o",
            "/work/*",
            "[ab].?",
        ] {
            assert!(fits(text), "{text}");
        }
        for text in ["src", "/a.o", "/src/a.o", "rc/a.o", "src/", "A.O", ".o"] {
            assert!(!fits(text), "{text}");
        }
    }

    #[test]
    fn more_folders_than_can_be_open() {
        let root = std::env::temp_dir().join(format!("ncdu-scan-{}", std::process::id()));
        let deep = OPEN * 2 + 10;
        // The path is longer than PATH_MAX of Linux, 4096 bytes.
        const NAME: &str = "a-name-of-forty-characters-to-fill-paths";
        fs::create_dir(&root).unwrap();
        let mut at = File::open(&root).unwrap();
        for _ in 0..deep {
            let entry = |name: &'static str| Entry {
                parent: Some(&at),
                name: Path::new(name),
            };
            entry(NAME).create_directory(0o700).unwrap();
            // It comes after the folder in every order.
            entry("z").create_new(0o600).unwrap();
            entry("a").create_new(0o600).unwrap();
            let next = entry(NAME).open_directory().unwrap();
            at = next;
        }
        let mut tree = Tree::new(false);
        let mut sink = Builder::new(&mut tree);
        let top = Top::open(&root).unwrap();
        let report = scan(&top, &Options::default(), &mut sink, &mut Quiet).unwrap();
        assert!(report.lost == 0 && report.error.is_none());
        let id = sink.top.unwrap();
        tree.root = Some(id);
        tree.count();
        assert_eq!(tree.items(id), deep as u64 * 3);
        assert_eq!(tree.flags(id), DIRECTORY);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_folder_that_was_not_read_whole_says_so() {
        let root = std::env::temp_dir().join(format!("ncdu-whole-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        fs::write(root.join("file"), "").unwrap();
        let at = Entry {
            parent: None,
            name: &root,
        };
        // This way of opening a folder does not allow reading it.
        let folder = at.pin_directory().unwrap();
        let mut tree = Tree::new(false);
        let mut sink = Builder::new(&mut tree);
        let options = Options::default();
        let report = scan_open(folder, &root, &options, &mut sink, &mut Quiet).unwrap();
        let id = sink.top.unwrap();
        assert_eq!(tree.flags(id), DIRECTORY | ERROR);
        assert_eq!(report.lost, 1);
        assert!(report
            .error
            .unwrap()
            .starts_with("Error reading directory: "));
        fs::remove_dir_all(&root).unwrap();
    }
}
