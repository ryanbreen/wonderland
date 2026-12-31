//! Unit files: their names, their text, the folders that they are looked for in, and the links
//! that enable, mask, and alias them, on a disk whose service manager need not run. By
//! systemd.unit(5), systemd.syntax(7), systemd.preset(5), and systemctl(1).
#![forbid(unsafe_code)]
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    env,
    ffi::OsString,
    fmt, fs,
    io::{self, Read},
    os::unix::fs::PermissionsExt,
    path::{Component, Path, PathBuf},
    rc::Rc,
};

use bu_sys::{errno::ELOOP, Entry as At};

mod around;
mod change;
mod name;
mod preset;
mod specifiers;
mod state;
pub mod text;

pub use change::{Change, How, Outcome};
pub use name::{escape, escape_path, meant, unescape, Meant, Name, TYPES};
pub use preset::{Mode, Rule};
pub use state::State;

/// The largest unit file.
const FILE: u64 = 16 << 20;
/// The most links that lead from one to the next.
const HOPS: usize = 40;
const NULL: &str = "/dev/null";

/// Whose units these are.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Scope {
    #[default]
    System,
    /// Of the user that asks.
    User,
    /// Of all users.
    Global,
}

/// What a folder of units is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    /// Made over D-Bus, or by a generator.
    Transient,
    Generated,
    /// The administrator's, or the user's.
    Config,
    /// Gone with the next start.
    Runtime,
    Vendor,
}

#[derive(Debug)]
struct Folder {
    /// As the system sees it, without the root.
    path: PathBuf,
    place: Place,
}

/// Why nothing was done with a unit.
#[derive(Debug)]
pub enum Problem {
    Missing(String),
    Masked(PathBuf),
    Generated(PathBuf),
    /// A link where a file has to stand.
    Linked(String),
    /// Links that end nowhere, for the state of a unit.
    Loop,
    Name(String),
    Reference(String),
    Template(Name, String),
    Alias(Name, String),
    Specifier(specifiers::Bad, String),
    /// Something else stands there, and where it leads if it is a link.
    Exists(PathBuf, Option<PathBuf>),
    Relative(String),
    Io(Option<PathBuf>, io::Error),
    /// The name of the unit whose file is damaged, and how.
    Broken(String, &'static str),
    Argument,
}

impl Problem {
    /// What stands between `Failed to enable unit` and the colon.
    pub fn at(&self) -> String {
        match self {
            Self::Io(Some(path), e) if e.kind() != io::ErrorKind::NotFound => {
                format!(" {}", path.display())
            }
            Self::Broken(name, _) => format!(" {name}"),
            _ => String::new(),
        }
    }
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing(name) => write!(f, "Unit {name} does not exist"),
            Self::Masked(path) => write!(f, "Unit {} is masked", path.display()),
            Self::Generated(path) => {
                write!(f, "Unit {} is transient or generated", path.display())
            }
            Self::Linked(name) => write!(f, "Refusing to operate on linked unit file {name}"),
            Self::Loop => f.write_str("Too many levels of symbolic links"),
            Self::Name(name) => write!(f, "Invalid unit name {name}"),
            Self::Reference(name) => write!(f, "Invalid unit reference {name}"),
            Self::Template(name, target) => write!(
                f,
                "Refusing to operate on template unit {name} when destination unit {target} is a non-template unit"
            ),
            Self::Alias(name, alias) => write!(f, "Cannot alias {name} as {alias}"),
            Self::Specifier(specifiers::Bad::Unknown, text) => {
                write!(f, "Invalid specifier in unit {text}")
            }
            Self::Specifier(specifiers::Bad::Unresolved, text) => {
                write!(f, "Cannot resolve specifiers in unit {text}")
            }
            Self::Exists(path, None) => write!(f, "File '{}' already exists", path.display()),
            Self::Exists(path, Some(to)) => write!(
                f,
                "File '{}' already exists and is a symlink to {}",
                path.display(),
                to.display()
            ),
            Self::Relative(name) => write!(
                f,
                "Non-absolute paths are not allowed when --root= is used: {name}"
            ),
            Self::Io(Some(path), e) if e.kind() == io::ErrorKind::NotFound => {
                write!(f, "Unit {} does not exist", path.display())
            }
            Self::Io(_, e) => f.write_str(&bu_sys::errno::reason(e)),
            Self::Broken(_, why) => f.write_str(why),
            Self::Argument => f.write_str("Invalid argument."),
        }
    }
}

/// What the `[Install]` section of a unit and of its drop-ins says.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Install {
    pub alias: Vec<String>,
    pub wanted_by: Vec<String>,
    pub required_by: Vec<String>,
    pub upheld_by: Vec<String>,
    pub also: Vec<String>,
    pub instance: Option<String>,
}

impl Install {
    /// Whether enabling the unit makes a link.
    fn links(&self) -> bool {
        [
            &self.alias,
            &self.wanted_by,
            &self.required_by,
            &self.upheld_by,
        ]
        .iter()
        .any(|list| !list.is_empty())
    }
}

/// A unit that was found: its real name, and the file behind it.
#[derive(Clone, Debug)]
pub struct Found {
    pub name: Name,
    /// As the system sees it, without the root.
    pub path: PathBuf,
    place: Place,
    /// The file is outside of the folders, behind a link with the name.
    linked: bool,
}

/// What stands under one name in one folder.
enum Entry {
    File,
    Null,
    /// A link to a name in one of the folders.
    Inside(Name),
    /// A link to a file elsewhere.
    Outside(PathBuf),
}

/// The folders of units of one system.
#[derive(Debug)]
pub struct Units {
    root: PathBuf,
    /// The same, open, if it is not the root of this system.
    top: Option<fs::File>,
    folders: Vec<Folder>,
    /// Where links are made: for good, and until the next start.
    linked: Vec<(PathBuf, Place)>,
    presets: Vec<PathBuf>,
    /// What to tell about the files that were read.
    notes: RefCell<Vec<String>>,
    /// The sections that were read, by the name of the unit.
    read: RefCell<HashMap<String, Rc<Install>>>,
    scope: Scope,
    /// Units that are there without a file.
    also: HashSet<String>,
    /// What stands beside the files, until a link changes.
    around: RefCell<Option<around::Around>>,
}

/// The folder below an open one, by names alone. None of them may be a link: whoever can write there
/// could put one in the way at any time, and it would lead out of the root.
fn down(top: &fs::File, below: &Path, make: bool) -> io::Result<fs::File> {
    let mut dir = top.try_clone()?;
    for part in below {
        let at = At {
            parent: Some(&dir),
            name: Path::new(part),
        };
        let next = match at.pin_directory_nofollow() {
            Err(e) if make && e.kind() == io::ErrorKind::NotFound => {
                match at.create_directory(0o777) {
                    Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
                    _ => at.pin_directory_nofollow(),
                }
            }
            next => next,
        }?;
        dir = next;
    }
    Ok(dir)
}

/// Where a link in `dir` leads, without its dots.
fn clean(dir: &Path, to: &Path) -> PathBuf {
    let mut clean = PathBuf::from("/");
    for part in dir.join(to).components() {
        match part {
            Component::ParentDir => {
                clean.pop();
            }
            Component::Normal(part) => clean.push(part),
            _ => {}
        }
    }
    clean
}

fn folder(path: impl Into<PathBuf>, place: Place) -> Folder {
    let path = path.into();
    Folder { path, place }
}

/// A variable that holds an absolute path.
fn variable(name: &str) -> Option<PathBuf> {
    env::var_os(name)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

fn listed(name: &str, default: &[&str]) -> Vec<PathBuf> {
    let set = env::var_os(name).filter(|value| !value.is_empty());
    let list = set.map(|value| env::split_paths(&value).collect::<Vec<_>>());
    let list = list.unwrap_or_else(|| default.iter().map(PathBuf::from).collect());
    list.into_iter().filter(|p| p.is_absolute()).collect()
}

fn system_folders(kind: &str) -> Vec<Folder> {
    let run = |name: &str| format!("/run/systemd/{name}");
    vec![
        folder(format!("/etc/systemd/{kind}.control"), Place::Transient),
        folder(run(&format!("{kind}.control")), Place::Transient),
        folder(run("transient"), Place::Transient),
        folder(run("generator.early"), Place::Generated),
        folder(format!("/etc/systemd/{kind}"), Place::Config),
        folder(format!("/etc/systemd/{kind}.attached"), Place::Vendor),
        folder(run(kind), Place::Runtime),
        folder(run(&format!("{kind}.attached")), Place::Vendor),
        folder(run("generator"), Place::Generated),
        folder(format!("/usr/local/lib/systemd/{kind}"), Place::Vendor),
        folder(format!("/usr/lib/systemd/{kind}"), Place::Vendor),
        folder(run("generator.late"), Place::Generated),
    ]
}

fn global_folders() -> Vec<Folder> {
    let mut all = vec![
        folder("/etc/systemd/user", Place::Config),
        folder("/run/systemd/user", Place::Runtime),
    ];
    let data = listed("XDG_DATA_DIRS", &["/usr/local/share", "/usr/share"]);
    all.extend(
        data.into_iter()
            .map(|dir| folder(dir.join("systemd/user"), Place::Vendor)),
    );
    all.push(folder("/usr/local/lib/systemd/user", Place::Vendor));
    all.push(folder("/usr/lib/systemd/user", Place::Vendor));
    all
}

/// The folders of a user, by table 2 of systemd.unit(5).
fn user_folders() -> Result<Vec<Folder>, Problem> {
    let home = variable("HOME");
    let base = |name: &str, below: &str| {
        variable(name).or_else(|| home.as_ref().map(|home| home.join(below)))
    };
    let config = base("XDG_CONFIG_HOME", ".config").ok_or(Problem::Argument)?;
    let run = variable("XDG_RUNTIME_DIR");
    let mut all = vec![folder(
        config.join("systemd/user.control"),
        Place::Transient,
    )];
    let mut running = |name: &str, place| {
        if let Some(run) = &run {
            all.push(folder(run.join("systemd").join(name), place));
        }
    };
    running("user.control", Place::Transient);
    running("transient", Place::Transient);
    running("generator.early", Place::Generated);
    all.push(folder(config.join("systemd/user"), Place::Config));
    for dir in listed("XDG_CONFIG_DIRS", &["/etc/xdg"]) {
        all.push(folder(dir.join("systemd/user"), Place::Vendor));
    }
    let run = run.map(|run| run.join("systemd"));
    let at = |name: &str| run.as_ref().map(|run| run.join(name));
    all.push(folder("/etc/systemd/user", Place::Config));
    all.extend(at("user").map(|path| folder(path, Place::Runtime)));
    all.push(folder("/run/systemd/user", Place::Runtime));
    all.extend(at("generator").map(|path| folder(path, Place::Generated)));
    if let Some(data) = base("XDG_DATA_HOME", ".local/share") {
        all.push(folder(data.join("systemd/user"), Place::Vendor));
    }
    all.extend(global_folders().into_iter().skip(2));
    all.extend(at("generator.late").map(|path| folder(path, Place::Generated)));
    Ok(all)
}

impl Units {
    /// The units below `root`. $SYSTEMD_UNIT_PATH stands before the usual folders, or for them.
    pub fn new(root: Option<&Path>, scope: Scope) -> Result<Self, Problem> {
        let root = match root {
            Some(root) => {
                let real = fs::canonicalize(root);
                real.map_err(|e| Problem::Io(None, e))?
            }
            None => PathBuf::from("/"),
        };
        if scope == Scope::User && root != Path::new("/") {
            return Err(Problem::Argument);
        }
        let top = At {
            parent: None,
            name: &root,
        };
        let top = (root != Path::new("/")).then(|| top.pin_directory_nofollow());
        let top = top.transpose().map_err(|e| Problem::Io(None, e))?;
        let (kind, usual) = match scope {
            Scope::System => ("system", system_folders("system")),
            Scope::Global => ("user", global_folders()),
            Scope::User => ("user", user_folders()?),
        };
        let made = |f: &&Folder| matches!(f.place, Place::Config | Place::Runtime);
        let linked: Vec<_> = usual
            .iter()
            .filter(made)
            .map(|f| (f.path.clone(), f.place))
            .collect();
        let mut folders = Vec::new();
        let mut alone = false;
        if let Some(set) = env::var_os("SYSTEMD_UNIT_PATH").filter(|set| !set.is_empty()) {
            alone = true;
            for path in env::split_paths(&set) {
                alone &= !path.as_os_str().is_empty();
                if path.is_absolute() {
                    folders.push(folder(path, Place::Vendor));
                }
            }
        }
        for one in usual {
            if !alone && !folders.iter().any(|f: &Folder| f.path == one.path) {
                folders.push(one);
            }
        }
        // Where /lib is a folder of its own and no link to /usr/lib, packages have units there too.
        if !alone && scope == Scope::System {
            let apart = fs::symlink_metadata(root.join("lib")).is_ok_and(|data| data.is_dir());
            let late = folders.iter().rposition(|f| f.place == Place::Generated);
            if let Some(late) = late.filter(|_| apart) {
                folders.insert(late, folder("/lib/systemd/system", Place::Vendor));
            }
        }
        let mut presets: Vec<_> = ["/etc", "/run", "/usr/local/lib", "/usr/lib"]
            .iter()
            .map(|dir| PathBuf::from(format!("{dir}/systemd/{kind}-preset")))
            .collect();
        if scope == Scope::User {
            let own = linked.first().and_then(|(path, _)| path.parent());
            presets.splice(..0, own.map(|dir| dir.join("user-preset")));
        }
        Ok(Self {
            root,
            top,
            folders,
            linked,
            presets,
            notes: RefCell::default(),
            read: RefCell::default(),
            scope,
            also: HashSet::new(),
            around: RefCell::default(),
        })
    }

    /// What there is to tell about the files that were read since the last call.
    pub fn notes(&self) -> Vec<String> {
        self.notes.take()
    }
    fn note(&self, text: String) {
        self.notes.borrow_mut().push(text);
    }

    /// A path of the system as this process sees it, for people.
    fn shown(&self, path: &Path) -> PathBuf {
        match path.strip_prefix("/") {
            Ok(below) if self.root != Path::new("/") => self.root.join(below),
            _ => path.into(),
        }
    }

    /// A path of the system as this process has to open it: each link on the way is followed
    /// below the root, and the last one too if `whole`.
    fn real(&self, path: &Path, whole: bool) -> io::Result<PathBuf> {
        if self.root == Path::new("/") {
            return if whole {
                fs::canonicalize(path)
            } else {
                Ok(path.into())
            };
        }
        let mut hops = 0;
        let mut at = PathBuf::new();
        let mut rest: Vec<_> = path
            .components()
            .rev()
            .map(|c| c.as_os_str().to_owned())
            .collect();
        while let Some(part) = rest.pop() {
            match Path::new(&part).components().next() {
                Some(Component::RootDir) => at = PathBuf::new(),
                Some(Component::ParentDir) => {
                    at.pop();
                }
                Some(Component::Normal(_)) => {
                    at.push(&part);
                    let here = self.root.join(&at);
                    if rest.is_empty() && !whole {
                        break;
                    }
                    match fs::read_link(&here) {
                        Ok(to) => {
                            hops += 1;
                            if hops > HOPS {
                                return Err(io::Error::from_raw_os_error(ELOOP));
                            }
                            at.pop();
                            let parts = to.components().rev();
                            rest.extend(parts.map(|c| c.as_os_str().to_owned()));
                        }
                        Err(e) if e.kind() == io::ErrorKind::InvalidInput => {}
                        Err(e) if whole => return Err(e),
                        Err(_) => {}
                    }
                }
                _ => {}
            }
        }
        Ok(self.root.join(at))
    }

    /// The open folder in which a path of the system is, and its name there, for a change. With
    /// `make`, folders that are missing are made.
    fn spot(&self, path: &Path, make: bool) -> io::Result<(fs::File, OsString)> {
        let real = self.real(path, false)?;
        let (Some(dir), Some(name)) = (real.parent(), real.file_name()) else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        let dir = match (&self.top, dir.strip_prefix(&self.root)) {
            (Some(top), Ok(below)) => down(top, below, make)?,
            _ => {
                if make {
                    // What fails here fails again with the folder, which then tells it.
                    let _ = fs::create_dir_all(dir);
                }
                let dir = At {
                    parent: None,
                    name: dir,
                };
                dir.pin_directory()?
            }
        };
        Ok((dir, name.to_owned()))
    }

    /// Removes an entry of a folder.
    fn erase(&self, path: &Path, directory: bool) -> io::Result<()> {
        self.around.take();
        let (dir, name) = self.spot(path, false)?;
        let at = At {
            parent: Some(&dir),
            name: Path::new(&name),
        };
        at.remove(directory)
    }

    fn metadata(&self, path: &Path) -> io::Result<fs::Metadata> {
        fs::symlink_metadata(self.real(path, false)?)
    }
    fn contents(&self, path: &Path) -> io::Result<Vec<u8>> {
        let mut file = fs::File::open(self.real(path, true)?)?;
        if !file.metadata()?.is_file() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut bytes = Vec::new();
        file.by_ref().take(FILE + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > FILE {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        Ok(bytes)
    }
    /// Whether a path is one of the folders, or leads to one, as /lib/systemd/system does.
    fn is_folder(&self, path: &Path) -> bool {
        let leads = |real: PathBuf| {
            let same = |f: &Folder| self.real(&f.path, true).is_ok_and(|own| own == real);
            self.folders.iter().any(same)
        };
        self.folders.iter().any(|f| f.path == path) || self.real(path, true).is_ok_and(leads)
    }

    /// What a link in `dir` leads to, as an absolute path of the system.
    fn target(&self, dir: &Path, path: &Path) -> io::Result<PathBuf> {
        Ok(clean(dir, &fs::read_link(self.real(path, false)?)?))
    }

    /// What stands under exactly this name, in the first folder that has it.
    fn entry(&self, name: &Name) -> Result<Option<(Entry, PathBuf, Place)>, Problem> {
        for folder in &self.folders {
            let path = folder.path.join(name.as_str());
            let Ok(data) = self.metadata(&path) else {
                continue;
            };
            let wrong = |e| Problem::Io(None, e);
            let entry = if data.is_symlink() {
                let to = self.target(&folder.path, &path).map_err(wrong)?;
                self.leads(name, to)
            } else if data.is_file() {
                if data.len() == 0 {
                    Entry::Null
                } else {
                    Entry::File
                }
            } else if data.is_dir() {
                return Err(wrong(io::ErrorKind::IsADirectory.into()));
            } else {
                Entry::Null
            };
            return Ok(Some((entry, path, folder.place)));
        }
        Ok(None)
    }

    fn leads(&self, name: &Name, to: PathBuf) -> Entry {
        if to == Path::new(NULL) {
            return Entry::Null;
        }
        let inside = to.parent().is_some_and(|dir| self.is_folder(dir));
        let next = to.file_name().and_then(|n| n.to_str()).and_then(Name::new);
        match next {
            Some(next) if inside => {
                let next = match name.instance() {
                    Some(own) if next.is_template() => next.with(own).unwrap_or(next),
                    _ => next,
                };
                Entry::Inside(next)
            }
            _ => Entry::Outside(to),
        }
    }

    /// The unit behind a name. With `strict`, a link in the folders of the administrator is
    /// refused, because it would be followed to another unit's file.
    fn find(&self, asked: &Name, strict: bool) -> Result<Found, Problem> {
        let mut name = asked.clone();
        for _ in 0..HOPS {
            let entry = match self.entry(&name)? {
                None => name.template().map_or(Ok(None), |t| self.entry(&t))?,
                own => own,
            };
            let Some((entry, path, place)) = entry else {
                return Err(Problem::Missing(name.to_string()));
            };
            let entry = match entry {
                // The link of a template leads each instance to one with the same instance.
                Entry::Inside(next) if next.is_template() => match name.instance() {
                    Some(own) => Entry::Inside(next.with(own).unwrap_or(next)),
                    None => Entry::Inside(next),
                },
                entry => entry,
            };
            let mut found = Found {
                name: name.clone(),
                path,
                place,
                linked: false,
            };
            match entry {
                Entry::Null => return Err(Problem::Masked(self.shown(&found.path))),
                Entry::File => return Ok(found),
                Entry::Outside(to) => {
                    let real = self.real(&to, true).and_then(fs::metadata);
                    match real {
                        Ok(data) if data.len() == 0 => {
                            return Err(Problem::Masked(self.shown(&found.path)))
                        }
                        Ok(_) => {}
                        Err(e) if e.raw_os_error() == Some(ELOOP) => return Err(Problem::Loop),
                        Err(_) => return Err(Problem::Missing(name.to_string())),
                    }
                    found.path = to;
                    found.linked = true;
                    return Ok(found);
                }
                Entry::Inside(next) => {
                    if next == name {
                        return Err(Problem::Loop);
                    }
                    if strict && matches!(place, Place::Config | Place::Runtime) {
                        return Err(Problem::Linked(asked.to_string()));
                    }
                    name = next;
                }
            }
        }
        Err(Problem::Loop)
    }

    /// The names in a folder, in the order in which the disk gives them.
    fn names(&self, dir: &Path) -> Vec<String> {
        let Ok(found) = self.real(dir, true).and_then(fs::read_dir) else {
            return Vec::new();
        };
        found
            .flatten()
            .filter_map(|entry| entry.file_name().into_string().ok())
            .collect()
    }

    /// The `[Install]` section of a unit, with its drop-ins.
    pub fn install(&self, unit: &Found) -> Result<Rc<Install>, Problem> {
        if let Some(known) = self.read.borrow().get(unit.name.as_str()) {
            return Ok(known.clone());
        }
        let mut install = Install::default();
        self.take(&mut install, &unit.name, &unit.path)?;
        for path in self.own_dropins(&unit.name) {
            self.take(&mut install, &unit.name, &path)?;
        }
        let install = Rc::new(install);
        let name = unit.name.to_string();
        self.read.borrow_mut().insert(name, install.clone());
        Ok(install)
    }

    /// The files that can change the `[Install]` section of a unit: no others count for it than those
    /// of its own name and of its template.
    fn own_dropins(&self, name: &Name) -> Vec<PathBuf> {
        let mut found: HashMap<String, PathBuf> = HashMap::new();
        for name in [Some(name.clone()), name.template()].into_iter().flatten() {
            for folder in &self.folders {
                let dir = folder.path.join(format!("{name}.d"));
                for file in self.names(&dir) {
                    if file.ends_with(".conf") && !file.starts_with('.') {
                        let path = dir.join(&file);
                        found.entry(file).or_insert(path);
                    }
                }
            }
        }
        let mut found: Vec<_> = found.into_iter().collect();
        found.sort();
        found.into_iter().map(|(_, path)| path).collect()
    }

    fn take(&self, install: &mut Install, name: &Name, path: &Path) -> Result<(), Problem> {
        let shown = self.shown(path);
        let failed = |e| Problem::Io(Some(shown.clone()), e);
        let real = match self.real(path, true) {
            // A drop-in that leads nowhere adds nothing.
            Err(_) if path.extension().is_some_and(|e| e == "conf") => return Ok(()),
            real => real.map_err(failed)?,
        };
        let data = fs::metadata(&real).map_err(failed)?;
        if !data.is_file() {
            return Ok(());
        }
        let bytes = self.contents(path).map_err(failed)?;
        let mode = data.permissions().mode();
        for (bit, what, which) in [
            (0o111, "executable", "executable permission bits"),
            (0o002, "world-writable", "world writability permission bits"),
        ] {
            if mode & bit != 0 {
                self.note(format!(
                    "Configuration file {} is marked {what}. Please remove {which}. Proceeding anyway.",
                    shown.display()
                ));
            }
        }
        let at = |line: usize, text: &str| self.note(format!("{}:{line}: {text}", shown.display()));
        let items = text::read(&bytes).map_err(|text::Broken(line, text)| {
            at(line, &text);
            Problem::Broken(name.to_string(), "Bad message")
        })?;
        let mut inside = false;
        for (line, item) in items {
            match item {
                text::Item::Section(section) => {
                    inside = section == "Install";
                    if !inside && !known(&section) {
                        at(line, &format!("Unknown section '{section}'. Ignoring."));
                    }
                }
                text::Item::Outside => at(line, "Assignment outside of section. Ignoring."),
                text::Item::Bare if inside => at(line, "Missing '=', ignoring line."),
                text::Item::Set { key, value } if inside => {
                    install.set(name, &key, &value, |text| at(line, text))?;
                }
                _ => {}
            }
        }
        Ok(())
    }
}

fn known(section: &str) -> bool {
    let first = |c: char| c.is_ascii_uppercase();
    let of_type = section.starts_with(first) && TYPES.contains(&&*section.to_ascii_lowercase());
    section == "Unit" || section.starts_with("X-") || of_type
}

impl Install {
    fn set(
        &mut self,
        name: &Name,
        key: &str,
        value: &str,
        note: impl Fn(&str),
    ) -> Result<(), Problem> {
        let list = match key {
            "Alias" => &mut self.alias,
            "WantedBy" => &mut self.wanted_by,
            "RequiredBy" => &mut self.required_by,
            "UpheldBy" => &mut self.upheld_by,
            "Also" => &mut self.also,
            "DefaultInstance" => {
                if name.is_template() || name.instance().is_some() {
                    let fine = value.is_empty() || name.with(value).is_some();
                    if !fine {
                        note(&format!("Invalid DefaultInstance= value \"{value}\"."));
                        return Err(Problem::Broken(name.to_string(), "Invalid argument"));
                    }
                    self.instance = Some(value.to_owned()).filter(|v| !v.is_empty());
                }
                return Ok(());
            }
            _ => {
                if !key.starts_with("X-") {
                    note(&format!(
                        "Unknown key '{key}' in section [Install], ignoring."
                    ));
                }
                return Ok(());
            }
        };
        let kind = name.kind();
        if key == "Alias" && ["mount", "slice", "swap", "automount"].contains(&kind) {
            note(&format!(
                "Alias= is not allowed for {kind} units, ignoring."
            ));
            return Ok(());
        }
        if value.is_empty() {
            list.clear();
            return Ok(());
        }
        match text::words(value) {
            Some(words) => list.extend(words),
            None => note(&format!(
                "Failed to parse {key}={value}, ignoring: Invalid argument"
            )),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
