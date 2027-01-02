//! A find expression is compiled once, then evaluated in traversal order.
//! Global traversal controls apply even inside a short-circuited expression.
#![forbid(unsafe_code)]
mod action;
mod output;
mod parse;
use action::Exec;
use bu_bytes::ByteSlice;
use bu_diag::Diagnostics;
use bu_quote::locale;
use bu_regex::Regex;
use bu_sys::accounts;
use bu_time::{Times, Timestamp, Zone};
use bu_walk::Follow;
use std::{
    cell::OnceCell,
    collections::{HashMap, HashSet},
    env,
    ffi::{OsStr, OsString},
    fs::{self, Metadata},
    io::{self, BufRead, Write},
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    process::ExitCode,
    sync::OnceLock,
    time::SystemTime,
};
use std::{fs::File, os::fd::AsFd, rc::Rc};

/// The name before each message, for a program that searches with this one.
static NAME: OnceLock<&'static str> = OnceLock::new();
fn diag() -> Diagnostics<'static> {
    Diagnostics(NAME.get().copied().unwrap_or("find"))
}
const HELP: &str = "Usage: find [-H|-L|-P] [-O0..3] [-D categories] [PATH...] [EXPRESSION]
Visit each starting point (default .) and its descendants. Print matches
unless an output, execution or deletion action is present.
 -H follow starting links, -L follow all links, -P keep links
 -depth -maxdepth N -mindepth N -xdev -daystart -follow -files0-from FILE
 -name GLOB -path GLOB -lname GLOB -regex RE (prefix i to ignore case)
 -regextype TYPE -type LIST -xtype LIST -empty -size N[bcwkMG]
 -perm MODE -user NAME -group NAME -uid N -gid N -nouser -nogroup
 -inum N -links N -samefile FILE -readable -writable -executable -fstype TYPE
 -[acm]time N -[acm]min N -newer FILE -newerXY REFERENCE -used N
 Prefix numeric tests with + for more or - for less.
 -print -print0 -printf FORMAT -ls (insert f for file output)
 -exec CMD ... ;  -exec CMD ... {} +  -execdir -ok -okdir
 -delete -prune -quit -true -false
 Combine tests with ( ), !, -a (implicit), -o and comma, in descending precedence.
 --help displays this summary and --version prints the version.
";
type Result<T> = std::result::Result<T, String>;
const DAY: i128 = 86_400_000_000_000;
struct Plan {
    walk: bu_walk::Options,
    min: usize,
    max: usize,
    depth: bool,
    ignore_race: bool,
    level: u8,
    debug: HashSet<String>,
    files: Option<OsString>,
    zone: Zone,
    times: Times,
    now: Timestamp,
    daystart: bool,
    roots: Vec<PathBuf>,
    implicit: bool,
    /// How many actions remove a file, or can: -delete, and those that run a command.
    acts: usize,
    outputs: Vec<Rc<output::Named>>,
}
impl Plan {
    fn trace(&self, category: &str) -> bool {
        self.debug.contains(category) || self.debug.contains("all")
    }
    fn follow(&self, depth: usize) -> bool {
        self.walk.follow == Follow::Logical || depth == 0 && self.walk.follow == Follow::Arguments
    }
}
struct State<'a> {
    plan: &'a Plan,
    origin: io::Result<File>,
    out: &'a mut dyn Write,
    failed: bool,
    quit: bool,
    prune: bool,
    tested: usize,
    matched: usize,
    /// The type of the file system on each device so far.
    kinds: HashMap<u64, OsString>,
    /// Whether an -execdir with + has names that wait for its command.
    waiting: bool,
    /// The widths of the columns of -ls, which grow with what they held.
    widths: output::Widths,
    /// The last parts of the places where something is mounted, once a test asks for them.
    mounted: OnceCell<Option<HashSet<OsString>>>,
}
impl State<'_> {
    fn origin(&self) -> io::Result<&File> {
        self.origin.as_ref().map_err(|err| {
            err.raw_os_error()
                .map(io::Error::from_raw_os_error)
                .unwrap_or_else(|| io::Error::new(err.kind(), bu_diag::file_error(&err)))
        })
    }

    fn error(&mut self, path: &Path, error: io::Error) {
        self.tell(format!("{}: {}", locale(path), bu_diag::file_error(&error)));
    }
    /// Report a failure after the names that go before it.
    fn tell(&mut self, text: String) {
        self.failed = true;
        // One that cannot be written is told of at the end.
        let _ = self.out.flush();
        diag().error(text, 1);
    }
}
struct Entry<'a> {
    path: &'a Path,
    parent: &'a Rc<File>,
    leaf: &'a Path,
    identity: (u64, u64),
    root: &'a Path,
    depth: usize,
    /// The bits of the mode that say the kind, as the file has them or its
    /// directory does.
    kind: u32,
    /// The number that the directory has for the file, or 0.
    inode: u64,
    /// Looked for when a test or an action asks, because that takes longer than
    /// to read the name.
    meta: OnceCell<Metadata>,
    follow: bool,
}
const KIND: u32 = 0o170000;
const DIRECTORY: u32 = 0o040000;
const REGULAR: u32 = 0o100000;
const SYMLINK: u32 = 0o120000;
impl Entry<'_> {
    fn meta(&self) -> io::Result<&Metadata> {
        if let Some(meta) = self.meta.get() {
            return Ok(meta);
        }
        let meta = metadata(self.leaf, self.follow, true)?;
        Ok(self.meta.get_or_init(|| meta))
    }
    /// The number of the file, without a look at it if the directory can tell. An action on this
    /// file or another one can have put a new file in its place since, and -delete must not take
    /// that one.
    fn inode(&self, s: &State) -> io::Result<u64> {
        let mounted = || {
            let all = bu_sys::mounts().ok()?.into_iter();
            Some(
                all.filter_map(|m| Some(Path::new(&m.target).file_name()?.to_owned()))
                    .collect(),
            )
        };
        // Some file systems have no number there, and say so with one of these.
        let is_told = !matches!(self.inode, 0 | 0xffff_ffff | u64::MAX)
            && s.plan.acts == 0
            && self.meta.get().is_none();
        // The directory has the number of what a mounted file covers.
        let names = s.mounted.get_or_init(mounted).as_ref().filter(|_| is_told);
        if names.is_some_and(|names| !names.contains(self.leaf.as_os_str())) {
            return Ok(self.inode);
        }
        Ok(self.meta()?.ino())
    }
    fn at(&self) -> bu_sys::Entry<'_> {
        bu_sys::Entry {
            parent: Some(self.parent),
            name: self.leaf,
        }
    }
    // Metadata and access operations use the pinned working directory.
    fn relative(&self) -> bu_sys::Entry<'_> {
        bu_sys::Entry {
            parent: None,
            name: self.leaf,
        }
    }
    fn directory(&self) -> io::Result<File> {
        let meta = self.meta()?;
        let expected = (meta.dev(), meta.ino());
        open_directory(self.leaf, self.follow, self.identity, expected)
    }
    fn name(&self) -> &OsStr {
        let bytes = self.path.as_os_str().as_bytes();
        let name = bytes.rsplit(|&b| b == b'/').find(|part| !part.is_empty());
        OsStr::from_bytes(name.unwrap_or(b"/"))
    }
    fn display_leaf(&self) -> OsString {
        let mut leaf = self.name().to_owned();
        if self.depth == 0 && leaf != "/" {
            // One slash stays of those that end the name of a starting point.
            if self.path.as_os_str().as_bytes().ends_with(b"/") {
                leaf.push("/");
            }
        }
        leaf
    }
    /// What stands before the last part of the path, spelled as the path is.
    fn folder(&self) -> &OsStr {
        let bytes = self.path.as_os_str().as_bytes();
        let end = bytes.iter().rposition(|&b| b != b'/').map_or(0, |n| n + 1);
        let slash = |part: &[u8]| part.iter().rposition(|&b| b == b'/');
        match slash(&bytes[..end]).or_else(|| slash(bytes)) {
            Some(n) => OsStr::from_bytes(&bytes[..n]),
            None => OsStr::new("."),
        }
    }
    fn kind(&self, follow: bool) -> char {
        // A link that was followed and is still a link leads nowhere.
        if follow == self.follow && !(follow && self.kind == SYMLINK) {
            return kind(self.kind);
        }
        match metadata(self.leaf, follow, false) {
            Ok(m) => kind(m.mode()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => 'N',
            Err(e) if e.kind() == io::ErrorKind::NotADirectory => 'N',
            Err(e) if e.raw_os_error() == Some(bu_sys::errno::ELOOP) => 'L',
            Err(_) => '?',
        }
    }
    /// Where a symbolic link leads, and nothing for another file.
    fn link(&self) -> io::Result<OsString> {
        match self.kind {
            SYMLINK => fs::read_link(self.leaf).map(PathBuf::into_os_string),
            _ => Ok(OsString::new()),
        }
    }
    /// The type of the file system that has the file, or that had it if it is gone.
    fn filesystem(&self) -> OsString {
        let folder = Path::new(".");
        let path = if self.kind == SYMLINK || self.leaf.as_os_str().is_empty() {
            folder
        } else {
            self.leaf
        };
        #[cfg(any(target_os = "macos", target_os = "freebsd", target_os = "linux"))]
        if let Ok(status) = bu_sys::statfs(path).or_else(|_| bu_sys::statfs(folder)) {
            if let Some(kind) = status.type_name() {
                return kind.to_owned();
            }
        }
        path.canonicalize()
            .ok()
            .and_then(|path| {
                bu_sys::mounts()
                    .ok()?
                    .into_iter()
                    .filter(|m| path.starts_with(&m.target))
                    .max_by_key(|m| m.target.len())
            })
            .map(|m| m.kind)
            .unwrap_or_default()
    }
}
fn kind(mode: u32) -> char {
    match mode & KIND {
        0o010000 => 'p',
        0o020000 => 'c',
        DIRECTORY => 'd',
        0o060000 => 'b',
        REGULAR => 'f',
        SYMLINK => 'l',
        0o140000 => 's',
        _ => 'U',
    }
}
fn metadata(path: &Path, follow: bool, fallback: bool) -> io::Result<Metadata> {
    if follow {
        match fs::metadata(path) {
            Err(e) if fallback && e.kind() == io::ErrorKind::NotFound => (),
            other => return other,
        }
    }
    fs::symlink_metadata(path)
}
fn stamp(m: &Metadata, k: char) -> Option<Timestamp> {
    let (s, n) = match k {
        'a' => (m.atime(), m.atime_nsec()),
        'c' => (m.ctime(), m.ctime_nsec()),
        'B' => {
            let t = m
                .created()
                .ok()?
                .duration_since(SystemTime::UNIX_EPOCH)
                .ok()?;
            (t.as_secs() as i64, t.subsec_nanos() as i64)
        }
        _ => (m.mtime(), m.mtime_nsec()),
    };
    Timestamp::new(s, n as u32).ok()
}
fn nanos(t: Timestamp) -> i128 {
    i128::from(t.seconds()) * 1_000_000_000 + i128::from(t.nanoseconds())
}

struct Number(char, i128);
impl Number {
    fn test(&self, x: i128) -> bool {
        match self.0 {
            '-' => x < self.1,
            '+' => x > self.1,
            _ => x == self.1,
        }
    }
}
enum Expr {
    And(Vec<Expr>),
    Or(Vec<Expr>),
    Comma(Vec<Expr>),
    Not(Box<Expr>),
    Const(bool),
    Glob(String, OsString, bool),
    Regex(Box<Regex>),
    Type(bool, String),
    Empty,
    Size(Number, i128),
    Perm(char, u32),
    Count(String, Number),
    /// Whether nobody has this file: no user (true) or no group. The second one is how many of
    /// `Plan::acts` come before it. If more come after it, a source with a doubt is one that cannot be read.
    Unknown(bool, usize),
    Access(u32),
    Filesystem(OsString),
    Same(u64, u64),
    Newer(char, Timestamp),
    Age(char, Number, i128, i128),
    /// The sign of the count, and the time that it stands for.
    Used(char, i128),
    Prune,
    Quit,
    Delete,
    Output(output::Output),
    Exec(Exec),
}
impl Expr {
    fn eval(&mut self, e: &Entry, s: &mut State) -> io::Result<bool> {
        if s.quit {
            return Ok(false);
        }
        Ok(match self {
            Self::And(v) => {
                for x in v {
                    if !x.eval(e, s)? {
                        return Ok(false);
                    }
                }
                true
            }
            Self::Or(v) => {
                for x in v {
                    if x.eval(e, s)? {
                        return Ok(true);
                    }
                }
                false
            }
            Self::Comma(v) => {
                let mut last = false;
                for x in v {
                    last = x.eval(e, s)?
                }
                last
            }
            Self::Not(x) => !x.eval(e, s)?,
            Self::Const(b) => *b,
            Self::Glob(which, pat, fold) => {
                let link;
                let text = match which.as_str() {
                    "name" => e.name(),
                    "lname" if e.kind != SYMLINK => return Ok(false),
                    "lname" => {
                        // Reading a link changes its access time, which a test can look at.
                        e.meta()?;
                        link = e.link()?;
                        &link
                    }
                    _ => e.path.as_os_str(),
                };
                let (pat, text) = (pat.as_bytes(), text.as_bytes());
                bu_walk::matches_in_locale(pat, text, *fold, bu_nls::own_places)
            }
            Self::Regex(r) => {
                let path = e.path.as_os_str().as_bytes();
                r.find_bytes(path)
                    .map_err(io::Error::other)?
                    .is_some_and(|range| range == (0..path.len()))
            }
            Self::Type(other, types) => {
                let k = if *other {
                    e.meta()?;
                    match e.kind(!e.follow) {
                        'N' | 'L' => 'l',
                        k => k,
                    }
                } else {
                    kind(e.kind)
                };
                types.contains(k)
            }
            Self::Empty => {
                if e.kind == DIRECTORY {
                    bu_sys::directory_names(&e.directory()?)?.is_empty()
                } else {
                    e.kind == REGULAR && e.meta()?.len() == 0
                }
            }
            Self::Size(n, unit) => n.test((i128::from(e.meta()?.len()) + *unit - 1) / *unit),
            Self::Perm(how, bits) => {
                let actual = e.meta()?.mode() & 0o7777;
                match how {
                    '-' => actual & *bits == *bits,
                    '/' => *bits == 0 || actual & *bits != 0,
                    _ => actual == *bits,
                }
            }
            Self::Count(field, n) if field == "-inum" => n.test(e.inode(s)?.into()),
            Self::Count(field, n) => {
                let m = e.meta()?;
                n.test(match field.as_str() {
                    "-uid" => m.uid() as i128,
                    "-gid" => m.gid() as i128,
                    _ => m.nlink() as i128,
                })
            }
            Self::Unknown(user, before) => {
                let m = e.meta()?;
                // What follows may remove the file, so only a new answer says
                // that there is no account. One that cannot be had is an error.
                let (known, name) = if *user {
                    (bu_sys::listed_owner(m.uid()), "accounts")
                } else {
                    (bu_sys::listed_group(m.gid()), "groups")
                };
                let now = || match user {
                    true => bu_sys::find_owner(m.uid()),
                    false => bu_sys::find_group(m.gid()),
                };
                let failed = |e: io::Error| {
                    let text = bu_diag::file_error(&e);
                    // Its kind would say that the file of the search is gone.
                    io::Error::other(format!("cannot read the {name}: {text}"))
                };
                let is_free = known.is_none() && now().map_err(failed)?.is_none();
                if is_free && s.plan.acts > *before {
                    let table = if *user {
                        accounts::Table::Users
                    } else {
                        accounts::Table::Groups
                    };
                    accounts::doubt(table).map_or(Ok(()), |why| Err(failed(why)))?;
                }
                is_free
            }
            Self::Access(mode) => {
                bu_sys::check_access(e.leaf.as_os_str().as_bytes(), *mode).is_ok()
            }
            Self::Filesystem(name) => {
                // A device has one file system. A rejected type often comes with others.
                let device = e.meta()?.dev();
                if let Some(kind) = s.kinds.get(&device) {
                    return Ok(*kind == *name);
                }
                let kind = e.filesystem();
                let is_same = kind == *name;
                // It is empty if it cannot be had for this file.
                if !kind.is_empty() {
                    s.kinds.insert(device, kind);
                }
                is_same
            }
            Self::Same(dev, ino) => {
                let m = e.meta()?;
                m.dev() == *dev && m.ino() == *ino
            }
            Self::Newer(k, t) => stamp(e.meta()?, *k).is_some_and(|a| a > *t),
            Self::Age(k, n, base, unit) => {
                stamp(e.meta()?, *k).is_some_and(|a| n.test((*base - nanos(a)).div_euclid(*unit)))
            }
            // A file that was read as it was changed counts in the first day.
            &mut Self::Used(sign, time) => match (stamp(e.meta()?, 'a'), stamp(e.meta()?, 'c')) {
                (Some(read), Some(changed)) => {
                    let used = nanos(read) - nanos(changed);
                    used >= 0
                        && match sign {
                            '+' => used > time,
                            '-' => used < time,
                            _ => (time - DAY..time).contains(&used),
                        }
                }
                _ => false,
            },
            Self::Prune => {
                s.prune = true;
                true
            }
            Self::Quit => {
                s.quit = true;
                true
            }
            Self::Delete => {
                if e.path.as_os_str() == "." {
                    return Ok(true);
                }
                // A followed directory needs rmdir even below the start.
                // A no-follow status would instead unlink the link itself.
                let is_directory = e.kind == DIRECTORY;
                let result = if e.depth == 0 && is_directory || e.follow == is_directory {
                    e.at().remove(is_directory)
                } else {
                    e.relative()
                        .status()
                        .and_then(|st| e.at().remove(st.is_dir()))
                };
                match result {
                    Ok(()) => true,
                    Err(err) if s.plan.ignore_race && err.kind() == io::ErrorKind::NotFound => true,
                    Err(err) => {
                        let message = if bu_sys::errno::directory_not_empty(&err) {
                            "Directory not empty".to_owned()
                        } else {
                            bu_diag::file_error(&err)
                        };
                        let name = locale(&e.path);
                        s.tell(format!("cannot delete {name}: {message}"));
                        false
                    }
                }
            }
            Self::Output(o) => {
                o.write(e, s)?;
                true
            }
            Self::Exec(cmd) => cmd.run(e, s)?,
        })
    }
    /// Run the commands of + for the names that they have, only those of -execdir if
    /// the search goes on.
    fn finish(&mut self, s: &mut State, is_end: bool) -> io::Result<()> {
        match self {
            Self::And(xs) | Self::Or(xs) | Self::Comma(xs) => {
                for x in xs {
                    x.finish(s, is_end)?
                }
            }
            Self::Not(x) => x.finish(s, is_end)?,
            Self::Exec(cmd) if is_end || cmd.local => cmd.flush(s)?,
            _ => (),
        }
        Ok(())
    }
}

fn open_directory(
    leaf: &Path,
    follow: bool,
    identity: (u64, u64),
    expected: (u64, u64),
) -> io::Result<File> {
    let relative = bu_sys::Entry {
        parent: None,
        name: leaf,
    };
    let link = if follow {
        let status = relative.status()?;
        if (status.st_dev, status.st_ino) != identity {
            return Err(io::Error::other("file changed during traversal"));
        }
        status.is_symlink()
    } else {
        false
    };
    let dir = if link {
        fs::OpenOptions::new()
            .read(true)
            .custom_flags(bu_sys::OpenFlags::DIRECTORY as i32)
            .open(leaf)?
    } else {
        relative.open_directory()?
    };
    bu_walk::verify_directory(&dir, expected)?;
    Ok(dir)
}

#[derive(Clone)]
struct Visit {
    leaf: PathBuf,
    depth: usize,
}
struct Frame {
    visit: Visit,
    display_len: usize,
    meta: Metadata,
    identity: (u64, u64),
    dir: Option<Rc<File>>,
}
enum Step {
    /// A name, and its kind and number if the directory says them.
    Enter(PathBuf, u32, u64),
    Leave,
}

fn pin(path: &Path) -> io::Result<File> {
    bu_sys::Entry {
        parent: None,
        name: path,
    }
    .pin_directory()
}

// Keep the starting directory and a bounded window of recent ancestors.
// A queued -execdir owns its own pin. On ascent refill a window at a time,
// checking every component exactly as on descent, never reopening a display path.
const WINDOW: usize = 3;
fn parent_dir(
    base: &Rc<File>,
    frames: &mut [Frame],
    plan: &Plan,
    place: &mut Option<Rc<File>>,
) -> io::Result<Rc<File>> {
    let Some(last) = frames.last() else {
        return Ok(base.clone());
    };
    if let Some(dir) = &last.dir {
        return Ok(dir.clone());
    }
    let keep = frames.len().saturating_sub(WINDOW);
    *place = None;
    let mut parent = base.clone();
    for (i, frame) in frames.iter_mut().enumerate() {
        if let Some(dir) = &frame.dir {
            parent = dir.clone();
            continue;
        }
        bu_sys::change_directory(parent.as_fd())?;
        let v = &frame.visit;
        let dir = open_directory(
            &v.leaf,
            plan.follow(v.depth),
            frame.identity,
            (frame.meta.dev(), frame.meta.ino()),
        )?;
        parent = Rc::new(dir);
        if i >= keep {
            frame.dir = Some(parent.clone());
        }
    }
    Ok(parent)
}

fn start(root: &Path) -> io::Result<(Visit, Rc<File>)> {
    let bytes = root.as_os_str().as_bytes();
    let end = bytes.iter().rposition(|&b| b != b'/').map_or(0, |i| i + 1);
    let (parent, leaf) = if end == 0 && !bytes.is_empty() {
        (Path::new("/"), Path::new("."))
    } else {
        let split = bytes[..end]
            .iter()
            .rposition(|&b| b == b'/')
            .map_or(0, |i| i + 1);
        let parent = if split == 0 {
            Path::new(".")
        } else {
            Path::new(OsStr::from_bytes(&bytes[..split]))
        };
        (parent, Path::new(OsStr::from_bytes(&bytes[split..end])))
    };
    // Pathname resolution follows intermediate links in a supplied operand.
    // Pin its parent before inspecting the final component.
    let dir = pin(parent)?;
    Ok((
        Visit {
            leaf: leaf.to_owned(),
            depth: 0,
        },
        Rc::new(dir),
    ))
}

fn search(plan: &Plan, expr: &mut Expr, out: &mut dyn Write) -> io::Result<bool> {
    let mut s = State {
        plan,
        out,
        // An absolute search can proceed even when "." cannot be searched.
        origin: pin(Path::new(".")),
        failed: false,
        prune: false,
        tested: 0,
        matched: 0,
        kinds: HashMap::new(),
        waiting: false,
        widths: output::Widths::default(),
        mounted: OnceCell::new(),
        quit: false,
    };
    let terminal = bu_sys::isatty_fd(1);
    let mut roots = plan.roots.iter().cloned();
    let mut stream = match &plan.files {
        Some(file) => match bu_io::input(file) {
            Ok(input) => Some(input),
            Err(e) if file == "-" => {
                let reason = bu_diag::file_error(&e);
                diag().error(format!("‘(standard input)’: read error: {reason}"), 1);
                return Ok(false);
            }
            Err(e) => {
                let name = locale(file);
                let reason = bu_diag::file_error(&e);
                diag().error(format!("cannot open {name} for reading: {reason}"), 1);
                return Ok(false);
            }
        },
        None => None,
    };
    let mut record = 0;
    loop {
        let path = if let Some(input) = &mut stream {
            let label = match plan.files.as_deref().unwrap() {
                file if file == "-" => OsStr::new("(standard input)"),
                file => file,
            };
            let label = locale(label);
            let mut bytes = Vec::new();
            match input.read_until(0, &mut bytes) {
                Ok(0) => break,
                Ok(_) => {}
                Err(e) => {
                    let reason = bu_diag::file_error(&e);
                    s.tell(format!("{label}: read error: {reason}"));
                    break;
                }
            }
            record += 1;
            if bytes.last() == Some(&0) {
                bytes.pop();
            }
            if bytes.is_empty() {
                s.tell(format!("{label}:{record}: invalid zero-length file name"));
                continue;
            }
            PathBuf::from(OsString::from_vec(bytes))
        } else if let Some(path) = roots.next() {
            path
        } else {
            break;
        };
        let root = &path;
        // An -execdir with + runs before the look at the next starting point, which
        // the command can change.
        if std::mem::take(&mut s.waiting) {
            if let Err(err) = expr.finish(&mut s, false) {
                s.error(root, err);
            }
        }
        let ready = if root.is_relative() || s.origin.is_ok() {
            s.origin()
                .and_then(|dir| bu_sys::change_directory(dir.as_fd()))
        } else {
            Ok(())
        };
        let (first, base) = match ready.and_then(|_| start(root)) {
            Ok(v) => v,
            Err(err) => {
                s.error(root, err);
                continue;
            }
        };
        // The directory that is the current one now, if it is known.
        let mut place: Option<Rc<File>> = None;
        let mut stack = vec![Step::Enter(first.leaf, 0, 0)];
        let mut display = root.clone();
        let mut frames: Vec<Frame> = Vec::new();
        let mut ancestors = HashSet::new();
        // One list for all folders, because the system would give its memory anew each time.
        let mut names = Vec::new();
        let mut device = None;
        let mut level = 0;
        while let Some(step) = stack.pop() {
            // Restore the exact directory spelling before a sibling or a
            // postorder visit. PathBuf::pop normalizes trailing /. and //.
            if let Some(frame) = frames.last() {
                let mut bytes = display.into_os_string().into_vec();
                bytes.truncate(frame.display_len);
                display = OsString::from_vec(bytes).into();
            }
            let (v, told, inode, previous) = match step {
                Step::Enter(leaf, kind, inode) => {
                    if !frames.is_empty() {
                        display.push(&leaf);
                    }
                    (
                        Visit {
                            leaf,
                            depth: frames.len(),
                        },
                        kind,
                        inode,
                        None,
                    )
                }
                Step::Leave => {
                    let Frame {
                        visit: v,
                        meta,
                        identity,
                        dir,
                        ..
                    } = frames.pop().unwrap();
                    // Ascend through the child handle, even after a rename.
                    // A followed link can lead elsewhere. If the identity
                    // differs, parent_dir must replay the verified descent.
                    if let (Some(child), Some(parent)) = (dir, frames.last_mut()) {
                        if parent.dir.is_none() {
                            place = None;
                            let up = bu_sys::change_directory(child.as_fd())
                                .and_then(|_| pin(Path::new("..")));
                            if let Ok(file) = up {
                                if bu_walk::verify_directory(
                                    &file,
                                    (parent.meta.dev(), parent.meta.ino()),
                                )
                                .is_ok()
                                {
                                    parent.dir = Some(Rc::new(file));
                                }
                            }
                        }
                    }
                    ancestors.remove(&(meta.dev(), meta.ino()));
                    if !plan.depth {
                        continue;
                    }
                    (v, 0, 0, Some((meta, identity)))
                }
            };
            // find is single-threaded. Resolve std metadata, link and access
            // calls in the pinned parent. Ordinary -exec uses origin.
            if plan.trace("search") {
                bu_sys::eprintln!(
                    "search: depth {} {}",
                    v.depth,
                    display.as_os_str().as_bytes().diagnostic()
                );
            }
            let result = (|| -> io::Result<()> {
                // It also runs before the search goes to another level.
                if v.depth != level {
                    level = v.depth;
                    if std::mem::take(&mut s.waiting) {
                        expr.finish(&mut s, false)?;
                    }
                }
                let parent = parent_dir(&base, &mut frames, plan, &mut place)?;
                if !place.as_ref().is_some_and(|dir| Rc::ptr_eq(dir, &parent)) {
                    place = None;
                    bu_sys::change_directory(parent.as_fd())?;
                    place = Some(parent.clone());
                }
                let trailing = v.depth == 0 && root.as_os_str().as_bytes().ends_with(b"/");
                let follow = plan.follow(v.depth) || trailing;
                let entering = previous.is_none();
                // Postorder visits still describe the original directory.
                let is_enough = match told {
                    0 | DIRECTORY => false,
                    SYMLINK => !follow,
                    _ => true,
                };
                let (meta, identity) = if let Some((meta, identity)) = previous {
                    (Some(meta), identity)
                } else if is_enough && !plan.trace("stat") {
                    (None, (0, 0))
                } else {
                    if plan.trace("stat") {
                        bu_sys::eprintln!("stat: {}", display.as_os_str().as_bytes().diagnostic());
                    }
                    let physical = fs::symlink_metadata(&v.leaf)?;
                    let identity = (physical.dev(), physical.ino());
                    let meta = if follow && physical.is_symlink() {
                        metadata(&v.leaf, true, !trailing)?
                    } else {
                        physical
                    };
                    if trailing && !meta.is_dir() {
                        return Err(io::Error::from_raw_os_error(20));
                    }
                    (Some(meta), identity)
                };
                let kind = meta.as_ref().map_or(told, |meta| meta.mode() & KIND);
                let id = meta
                    .as_ref()
                    .map_or((0, 0), |meta| (meta.dev(), meta.ino()));
                let is_directory = entering && kind == DIRECTORY;
                let descend = is_directory
                    && v.depth < plan.max
                    && (!plan.walk.one_file_system || *device.get_or_insert(id.0) == id.0);
                if is_directory && ancestors.contains(&id) {
                    let folder = |f: &&Frame| (f.meta.dev(), f.meta.ino()) == id;
                    let len = frames.iter().find(folder).map_or(0, |f| f.display_len);
                    let above = &display.as_os_str().as_bytes()[..len];
                    let text = format!(
                        "File system loop detected; {} is part of the same file system loop as {}.",
                        locale(&display),
                        locale(OsStr::from_bytes(above))
                    );
                    s.tell(text);
                    return Ok(());
                }
                if descend {
                    ancestors.insert(id);
                }
                let entry = Entry {
                    path: &display,
                    root,
                    depth: v.depth,
                    kind,
                    inode,
                    meta: meta.map(OnceCell::from).unwrap_or_default(),
                    follow,
                    parent: &parent,
                    leaf: &v.leaf,
                    identity,
                };
                s.prune = false;
                if v.depth >= plan.min && !(descend && plan.depth) {
                    s.tested += 1;
                    let verdict = expr.eval(&entry, &mut s);
                    if matches!(verdict, Ok(true)) {
                        s.matched += 1;
                    }
                    match verdict {
                        Ok(true) if plan.implicit && !s.quit => {
                            output::print(s.out, &display, b'\n', terminal)?
                        }
                        // The look at a file can wait until here.
                        Err(err)
                            if v.depth > 0
                                && plan.ignore_race
                                && err.kind() == io::ErrorKind::NotFound => {}
                        Err(err) => s.error(&display, err),
                        _ => {}
                    }
                }
                if descend && !s.quit {
                    if !s.prune {
                        let children = entry.directory().and_then(|dir| {
                            bu_sys::children_into(&dir, &mut names)?;
                            Ok(Rc::new(dir))
                        });
                        let depth = frames.len();
                        if depth > WINDOW {
                            frames[depth - WINDOW].dir = None;
                        }
                        let Some(meta) = entry.meta.into_inner() else {
                            return Ok(());
                        };
                        frames.push(Frame {
                            visit: v.clone(),
                            display_len: display.as_os_str().len(),
                            meta,
                            identity,
                            dir: children.as_ref().ok().cloned(),
                        });
                        stack.push(Step::Leave);
                        // In the order of the file system, as the reference has it.
                        children?;
                        let steps = names.drain(..).rev();
                        stack.extend(steps.map(|c| Step::Enter(c.name.into(), c.kind, c.inode)));
                    } else {
                        ancestors.remove(&id);
                    }
                }
                Ok(())
            })();
            if let Err(err) = result {
                if !(v.depth > 0 && plan.ignore_race && err.kind() == io::ErrorKind::NotFound) {
                    s.error(&display, err)
                }
            }
            if s.quit {
                break;
            }
        }
        if s.quit {
            break;
        }
    }
    if plan.trace("rates") {
        bu_sys::eprintln!("rates: expression matched {} of {}", s.matched, s.tested);
    }
    expr.finish(&mut s, true)?;
    for output in &plan.outputs {
        output.flush(&mut s);
    }
    Ok(!s.failed)
}

/// Search as the command does with these words, with `name` before each
/// message, and write what it would print to `out`. None means that the words
/// ask for no search, and that a message says why.
pub fn search_as(
    name: &'static str,
    args: &[OsString],
    out: &mut dyn Write,
) -> io::Result<Option<bool>> {
    let _ = NAME.set(name);
    match parse::parse(args) {
        Ok(Ok((plan, mut expr))) => search(&plan, &mut expr, out).map(Some),
        Ok(Err(_)) => Ok(None),
        Err(e) => {
            diag().error(e, 1);
            Ok(None)
        }
    }
}

/// Standard output. When it fails, the search goes on for the sake of its other actions, and
/// that is told once at the end, not for each file.
struct Told<'a> {
    out: &'a mut dyn Write,
    failed: Option<io::Error>,
}
impl Told<'_> {
    fn keep(&mut self, result: io::Result<()>) {
        self.failed = self.failed.take().or(result.err());
    }
}
impl Write for Told<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.failed.is_none() {
            let result = self.out.write_all(bytes);
            self.keep(result);
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        if self.failed.is_none() {
            let result = self.out.flush();
            self.keep(result);
        }
        Ok(())
    }
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    if let Err(e) = bu_sys::default_sigpipe() {
        return diag().error(e, 1);
    }
    let args: Vec<_> = argv.skip(1).collect();
    let (plan, mut expr) = match parse::parse(&args) {
        Ok(Ok(pair)) => pair,
        Ok(Err(code)) => return code,
        Err(e) => return diag().error(e, 1),
    };
    let mut success = false;
    let result = bu_diag::stdout(|out| {
        let mut out = Told { out, failed: None };
        success = search(&plan, &mut expr, &mut out)?;
        out.failed.map_or(Ok(()), Err)
    });
    if let Some(reason) = result.as_ref().err().and_then(bu_diag::write_reason) {
        diag().error(format!("‘standard output’: {reason}"), 1);
    }
    diag().finish(result, u8::from(!success))
}
