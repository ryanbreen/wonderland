//! One engine per invocation. Pass final destination names (including the
//! basename when targeting a directory). As with bu-walk, callers must keep
//! a source tree stable against concurrent renames, because it is read by path.
//! Below the first directory of a copy, whatever is made, moved aside, or
//! removed is in the directory that was open for it, and attributes go to the file
//! that was made or opened. Another directory or a link that takes a name during
//! the copy leads to neither.
#![forbid(unsafe_code)]
mod attributes;
mod backup;
mod beside;
mod caught;
#[cfg(test)]
mod changing;
mod failure;
mod forms;
mod names;
mod replacing;
mod source;
mod target;
mod tree;
pub use backup::{rename_new, Backup};
use bu_messages::{text, tr, Message};
use bu_sys::{acl::Held, Entry as Place, Status};
pub use bu_walk::Follow;
pub use failure::message;
use failure::{cannot, failed, just_created, said, through_own};
use names::{is_entry, Entry, Folder, Kind};
pub use names::{can_meet, entry, respelled, same_entry, Entries};
pub use replacing::Replacing;

use beside::Beside;
use std::{
    borrow::Cow,
    cell::{Cell, OnceCell, RefCell},
    collections::{HashMap, HashSet},
    ffi::{OsStr, OsString},
    fs::{self, File, Metadata},
    io::{self, Read, Seek, SeekFrom, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    process::Command,
    rc::Rc,
};
use target::Target;

#[derive(Clone, Copy, Default, Debug)]
pub struct Preserve {
    pub mode: bool,
    pub ownership: bool,
    pub timestamps: bool,
    pub links: bool,
    pub xattr: Xattr,
}
/// Whether extended attributes are copied, and what a refusal does.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum Xattr {
    #[default]
    No,
    /// Say nothing.
    Quiet,
    /// Say so, unless the file system has no such attributes.
    Report,
    /// Fail.
    Require,
}
impl Preserve {
    pub const BASIC: Self = Self {
        mode: true,
        ownership: true,
        timestamps: true,
        links: false,
        xattr: Xattr::No,
    };
    pub const ALL: Self = Self {
        links: true,
        xattr: Xattr::Report,
        ..Self::BASIC
    };
}
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum Sparse {
    #[default]
    Auto,
    Always,
    Never,
}
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum Overwrite {
    #[default]
    Replace,
    NoClobber,
    /// Leave it there, and fail.
    Refuse,
    Interactive,
}
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum Operation {
    #[default]
    Copy,
    HardLink,
    SymbolicLink,
    AttributesOnly,
    Move,
    Install {
        mode: u32,
        owner: Option<u32>,
        group: Option<u32>,
    },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Copy,
    Rename,
    Exchange,
    /// The copy of a move to another file system, and a directory of one.
    CrossDevice,
    CrossDirectory,
    Parent,
    /// The old destination went away first, or the source of a move last.
    Removed,
    RemovedDirectory,
    /// The destination stays as it was, for --debug.
    Skipped,
    /// How the data were copied, for --debug.
    Method {
        zeros: bool,
    },
}
#[derive(Clone, Debug)]
pub struct Options {
    /// Compare contents and requested attributes before installing.
    pub compare: bool,
    pub rename_only: bool,
    /// Give the two files of a move each other's names.
    pub exchange: bool,
    /// A link to a directory can stand for the directory that a copy goes into.
    pub keep_directory_symlink: bool,
    pub remove_destination: bool,
    pub one_file_system: bool,
    pub copy_contents: bool,
    /// The program that takes the symbols out of an installed file.
    pub strip: Option<OsString>,
    pub report: Option<Report>,
    /// Asked before each file of a tree. After a yes no more of the tree is copied, and
    /// each directory that was begun still gets its mode and its other attributes. A program
    /// that has lost its reader ends only between two calls of `run`, when none is half done.
    pub stop: Option<fn() -> bool>,
    /// Told of a problem that is no failure.
    pub warn: Option<fn(&Message)>,
    /// Also report how data were copied.
    pub debug: bool,
    /// Only clone, which this engine does not do.
    pub clone: bool,
    /// Never let the file system share the data of a file with its copy.
    pub apart: bool,
    pub parents: bool,
    /// The trees of several sources can meet in one folder.
    pub meets: bool,
    pub operation: Operation,
    pub recursive: bool,
    pub follow: Follow,
    pub preserve: Preserve,
    /// Give new files and directories the default mode, not the source's
    /// (`--no-preserve=mode`).
    pub default_mode: bool,
    pub sparse: Sparse,
    pub backup: Backup,
    pub overwrite: Overwrite,
    pub update: bool,
    /// For cp, unlink and recreate only if opening the destination fails.
    /// For mv, -f also suppresses the protected destination prompt.
    pub force: bool,
    /// The one source and the destination have the names that the user typed,
    /// so -bf of a file to itself asks for its backup.
    pub named: bool,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            compare: false,
            rename_only: false,
            exchange: false,
            keep_directory_symlink: false,
            remove_destination: false,
            one_file_system: false,
            copy_contents: false,
            strip: None,
            report: None,
            stop: None,
            warn: None,
            debug: false,
            clone: false,
            apart: false,
            parents: false,
            meets: false,
            operation: Operation::Copy,
            recursive: false,
            follow: Follow::Logical,
            preserve: Preserve::default(),
            default_mode: false,
            sparse: Sparse::Auto,
            backup: Backup::None,
            overwrite: Overwrite::Replace,
            update: false,
            force: false,
            named: false,
        }
    }
}
impl Options {
    /// Whether a copy of `m` opens it for its data, and does not make another
    /// link or special file like it.
    fn opens(&self, m: &Metadata) -> bool {
        m.is_file() || stream(m) && (!self.recursive || self.copy_contents)
    }
    pub fn recursive() -> Self {
        Self {
            recursive: true,
            follow: Follow::Physical,
            ..Self::default()
        }
    }
    pub fn moving() -> Self {
        Self {
            operation: Operation::Move,
            preserve: Preserve::ALL,
            ..Self::recursive()
        }
    }
    pub fn install() -> Self {
        Self {
            operation: Operation::Install {
                mode: 0o755,
                owner: None,
                group: None,
            },
            ..Self::default()
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Skipped,
    /// The same source came before.
    Repeated {
        directory: bool,
    },
    Done {
        backup: Option<PathBuf>,
    },
}

type Id = (u64, u64);
/// A name without the slashes at its end. What else is there, such as a dot, still counts.
pub fn trimmed(name: &Path) -> &Path {
    let bytes = name.as_os_str().as_bytes();
    let kept = bytes
        .iter()
        .rposition(|&b| b != b'/')
        .map_or(1, |at| at + 1);
    Path::new(OsStr::from_bytes(&bytes[..kept.min(bytes.len())]))
}
/// Whether the way to a file leads through the link that is entry NAME. LAST is whether a link at
/// its end is followed too.
fn leads_through(path: &Path, name: &Entry, last: bool) -> bool {
    // If nothing can tell, it does.
    passes(path, last, |link| is_entry(link, name).unwrap_or(true))
}
/// Whether the way to the directory at `path` leads through a link that is one of the names.
pub fn leads_through_any(path: &Path, names: &[&OsStr]) -> bool {
    passes(path, true, |link| {
        let mut names = names.iter().map(Path::new);
        names.any(|name| same_entry(name, link).unwrap_or(true))
    })
}
/// Whether a file on the way to the one at `path`, or that file, is the entry `name`. If nothing can
/// tell, it is.
pub fn is_on_the_way(path: &Path, name: &Path) -> bool {
    passes(path, true, |link| same_entry(link, name).unwrap_or(true))
        || fs::canonicalize(path).is_ok_and(|end| same_entry(&end, name).unwrap_or(true))
}
/// Whether FOUND says yes to one of the links on the way to PATH.
fn passes(path: &Path, last: bool, found: impl Fn(&Path) -> bool) -> bool {
    let parts = |path: &Path| -> Vec<OsString> {
        let parts = path.components().rev();
        parts.map(|part| part.as_os_str().to_owned()).collect()
    };
    let (mut at, mut rest) = (PathBuf::new(), parts(path));
    // The kernel follows no more links than these.
    let mut links = 40;
    while let Some(part) = rest.pop() {
        let above = at.clone();
        at.push(part);
        let Ok(link) = fs::read_link(&at) else {
            continue;
        };
        if found(&at) {
            return true;
        }
        if links > 0 && (last || !rest.is_empty()) {
            links -= 1;
            at = above;
            rest.extend(parts(&link));
        }
    }
    false
}
fn id(m: &Metadata) -> Id {
    (m.dev(), m.ino())
}
fn id_of(status: &Status) -> Id {
    (status.st_dev, status.st_ino)
}
fn stream(m: &Metadata) -> bool {
    let kind = m.file_type();
    kind.is_char_device() || kind.is_block_device() || kind.is_fifo()
}
fn lookup(p: &Path) -> io::Result<Option<Metadata>> {
    match fs::symlink_metadata(p) {
        Ok(m) => Ok(Some(m)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}
fn unopened(src: &Path) -> impl FnOnce(io::Error) -> io::Error + '_ {
    move |e| {
        let from = || bu_quote::diagnostic(src);
        failed(e, || tr!("cannot open %s for reading", from()))
    }
}
fn open(src: &Path) -> io::Result<File> {
    File::open(src).map_err(unopened(src))
}
fn directory_conflict(src: &Path, dst: &Path, source_directory: bool) -> io::Error {
    let (to, from) = (bu_quote::diagnostic(dst), bu_quote::diagnostic(src));
    said(
        if source_directory {
            io::ErrorKind::NotADirectory
        } else {
            io::ErrorKind::IsADirectory
        },
        match source_directory {
            true => tr!("cannot overwrite non-directory %s with directory %s", to, from),
            false => tr!("cannot overwrite directory %s with non-directory %s", to, from),
        },
    )
}

/// Install created the file, but could not give it the requested owner or group.
#[derive(Debug)]
pub struct OwnershipError(pub io::Error);
impl std::fmt::Display for OwnershipError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}
impl std::error::Error for OwnershipError {}

/// The name without quotes, if it needs none.
fn plain(path: &Path) -> bu_quote::Quoted {
    bu_diag::input_name(path.as_os_str())
}
fn same_file(src: &Path, dst: &Path) -> io::Error {
    let quote = |p: &Path| bu_quote::diagnostic(p);
    said(
        io::ErrorKind::InvalidInput,
        tr!("%s and %s are the same file", quote(src), quote(dst)),
    )
}
fn invalid(message: impl Into<Message>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.into())
}

pub struct Engine {
    options: Options,
    /// What it has made and the backups that it has moved there. Distinct names can share an inode
    /// or point to the same referent.
    names: RefCell<Entries>,
    // A later operand can name the same source inode. Check that the first
    // destination still names the inode we created before linking to it.
    links: HashMap<Id, (PathBuf, Id)>,
    /// Their copies. A later source does not write into one, which a link can still be made to.
    copies: HashSet<Id>,
    /// Those of them that the copy in a stage has added. Their paths change with its name.
    staged: Vec<Id>,
    /// The symbolic links that it has made, where something else can come to them.
    made_links: HashSet<Id>,
    /// The files that cp was given, each with the directory that has its name.
    sources: HashSet<(Id, Entry)>,
    /// The directories that cp was given, and where they went.
    trees: HashMap<Id, (PathBuf, Entry)>,
    /// Where a tree is prepared, and the name that messages show for it.
    stage: Option<(PathBuf, PathBuf)>,
    /// What is to replace a file, and the name that messages show for it.
    beside: RefCell<Option<(PathBuf, PathBuf)>>,
    /// What ends the copy of a stage early.
    caught: Option<Rc<caught::Caught>>,
    /// The signals that the last move has caught, for the next one.
    idle: Cell<Option<Rc<caught::Caught>>>,
    /// Another way to the directory that sources go to, and the name that messages show for it.
    detour: Option<(PathBuf, PathBuf)>,
    /// A new directory in one with a default ACL does not have it applied.
    umask: u32,
    /// The open directory that the names of a tree's copy are in at the moment.
    /// Without one, a name is looked up from the start.
    dir: Option<Rc<Held>>,
    /// What is known of that directory if this tree's copy has made it.
    new: Option<Rc<New>>,
    /// Which directory of a tree's copy that is.
    inside: Option<Id>,
    /// The directory that the operand goes to, while it does.
    above: Option<Id>,
    buffer: RefCell<Vec<u8>>,
    /// What a copy with a backup has made at the destination.
    made: Cell<Option<Id>>,
    /// The regular file that is being copied, once it is open and known to be the right one.
    input: RefCell<Option<Rc<File>>>,
}
type Report = fn(&Path, &Path, Option<&Path>, Action);
/// A file that a question is about. Its name is the one for messages, which a move that came
/// before can have made lead elsewhere.
pub struct Existing<'a> {
    pub name: &'a Path,
    pub status: &'a Metadata,
    /// Whether its permissions keep this user from writing to it.
    pub protected: bool,
}
type Prompt<'a> = dyn FnMut(&Existing<'_>) -> io::Result<bool> + 'a;

fn identical(src: &Path, dst: &Path, len: u64) -> io::Result<bool> {
    let (mut a, mut b) = (File::open(src)?, File::open(dst)?);
    let mut left = len;
    let (mut x, mut y) = ([0; 8192], [0; 8192]);
    while left != 0 {
        let n = left.min(x.len() as u64) as usize;
        a.read_exact(&mut x[..n])?;
        b.read_exact(&mut y[..n])?;
        if x[..n] != y[..n] {
            return Ok(false);
        }
        left -= n as u64;
    }
    Ok(true)
}

impl Engine {
    pub fn new(options: Options) -> Self {
        let umask = bu_sys::replace_umask(0o077);
        bu_sys::replace_umask(umask);
        Self {
            options,
            names: RefCell::default(),
            made_links: HashSet::new(),
            links: HashMap::new(),
            copies: HashSet::new(),
            staged: Vec::new(),
            sources: HashSet::new(),
            trees: HashMap::new(),
            stage: None,
            beside: RefCell::default(),
            caught: None,
            idle: Cell::default(),
            detour: None,
            umask,
            dir: None,
            new: None,
            inside: None,
            above: None,
            buffer: RefCell::default(),
            made: Cell::new(None),
            input: RefCell::default(),
        }
    }

    /// Where the last name of `path` is made or changed.
    fn at<'a>(&'a self, path: &'a Path) -> Place<'a> {
        backup::place(self.directory(), path)
    }
    fn directory(&self) -> Option<&File> {
        self.dir.as_ref().map(|dir| dir.file())
    }
    /// What `entry` has for a name in the open directory, or beside the operand.
    fn entry(&self, path: &Path) -> io::Result<Entry> {
        match (self.inside.or(self.above), &self.dir, path.file_name()) {
            (Some(id), _, Some(name)) => Ok((id, name.to_owned())),
            (_, Some(dir), Some(name)) => Ok((id(&dir.metadata()?), name.to_owned())),
            _ => entry(path),
        }
    }
    /// The folder that `path` is in, to ask it for a name.
    fn folder<'a>(&'a self, path: &'a Path) -> Folder<'a> {
        Folder {
            open: self.directory(),
            path,
        }
    }
    /// What this command has put where `path` leads, and whether it wrote the name so.
    fn found(&self, path: &Path) -> io::Result<Option<(Kind, bool)>> {
        if path.file_name().is_none() {
            return Ok(None);
        }
        let found = self.entry(path).and_then(|(dir, name)| {
            let mut names = self.names.borrow_mut();
            names.folder(dir).find(self.folder(path), &name)
        });
        found.map_err(|e| {
            let to = self.shown(path);
            failed(e, || tr!("cannot tell whether %s is just-created", to))
        })
    }
    /// Note that it has put something there. `before` is whether the name led to something.
    fn note(&self, path: &Path, kind: Kind, before: bool) -> io::Result<()> {
        let (dir, name) = self.entry(path)?;
        self.names.borrow_mut().folder(dir).made(&name, kind, before);
        Ok(())
    }
    /// Move the file at `dst` to the name `saved`, which leads to something if it is `taken`.
    fn set_aside(&self, dst: &Path, saved: &Path, taken: bool) -> io::Result<()> {
        let to = self.entry(saved)?;
        self.options.backup.set_aside_in(self.directory(), dst, saved, taken)?;
        self.moved(dst, &to, taken);
        // From now on it is the only copy of what was there, whatever fails next.
        let mut names = self.names.borrow_mut();
        names.folder(to.0).made(&to.1, Kind::Backup, true);
        Ok(())
    }
    fn moved(&self, from: &Path, to: &Entry, before: bool) {
        if let Some(from) = from.file_name() {
            self.names.borrow_mut().folder(to.0).moved(from, &to.1, before)
        }
    }
    fn backup_name(&self, path: &Path) -> io::Result<Option<PathBuf>> {
        self.options.backup.name_in(self.directory(), path)
    }

    /// Make the directory that a copy of the one with `m` goes into, with all
    /// of its owner's permissions, and return the mode for when it is complete.
    /// A default ACL (acl(5)) limits both. Nobody else gets more meanwhile, and
    /// the write bits that the umask takes away stay away also under an ACL. A
    /// parent can also give a directory its own set-group-ID bit, which stays.
    fn create_directory(&self, src: &Path, path: &Path, m: &Metadata) -> io::Result<Made> {
        let mode = self.source_mode(src, m) & !(self.umask & 0o022);
        let closed = self.closed();
        self.at(path)
            .create_directory(if closed { 0o700 } else { mode | 0o700 })?;
        let (dir, made) = self.accessible(path)?;
        let mut new = made.mode();
        if closed && !self.options.preserve.mode {
            new = new & 0o2000 | self.allowed(path, mode | 0o700);
        }
        // Only a list for what is made in a directory gives a new file one on Linux.
        let unlisted = cfg!(target_os = "linux")
            && closed
            && matches!(attributes::decode(dir.get(true)), Ok(None));
        Ok(Made {
            mode: (new | 0o1000) & mode | new & 0o2000,
            id: id(&made),
            dir,
            new: Rc::new(New {
                unlisted,
                ..New::default()
            }),
        })
    }

    /// Hold the directory at `path`, so that names in it can be used whatever
    /// happens to its own.
    fn enter(&self, path: &Path, how: Enter, expected: Id) -> io::Result<Rc<Held>> {
        let place = self.at(path);
        let dir = match how {
            Enter::Old { follow: true } => place.pin_directory(),
            Enter::Old { follow: false } => place.pin_directory_nofollow(),
            Enter::New => place.open_directory(),
        }?;
        bu_walk::verify_directory(&dir, expected)?;
        Ok(Rc::new(dir.into()))
    }

    /// Say `shown` for what goes to the directory at `path`.
    pub fn show_as(&mut self, path: PathBuf, shown: PathBuf) {
        self.detour = Some((path, shown))
    }

    /// The name that messages show for a path that can be in the stage or on the detour.
    fn name<'a>(&self, path: &'a Path) -> Cow<'a, Path> {
        let stands_for = |(stage, name): &(PathBuf, PathBuf)| {
            let rest = path.strip_prefix(stage).ok()?;
            Some(if rest.as_os_str().is_empty() {
                name.clone()
            } else {
                name.join(rest)
            })
        };
        let name = self.beside.borrow().as_ref().and_then(stands_for);
        let name = name.or_else(|| self.stage.as_ref().and_then(stands_for));
        let name = name.or_else(|| self.detour.as_ref().and_then(stands_for));
        name.map_or(Cow::Borrowed(path), Cow::Owned)
    }
    pub fn shown(&self, path: &Path) -> bu_quote::Quoted {
        bu_quote::diagnostic(&*self.name(path))
    }

    /// The destination did not come to be.
    fn cannot_create(&self, src: &Path, dst: &Path, m: &Metadata, e: io::Error) -> io::Error {
        let kind = m.file_type();
        let (to, from) = (self.shown(dst), bu_quote::diagnostic(src));
        let node = self.options.recursive && !self.options.copy_contents;
        let what = match self.options.operation {
            Operation::Move => tr!("cannot move %s to %s", from, to),
            _ if m.is_dir() => tr!("cannot create directory %s", to),
            Operation::HardLink => tr!("cannot create hard link %s to %s", to, from),
            Operation::SymbolicLink => tr!("cannot create symbolic link %s to %s", to, from),
            _ if m.is_symlink() => tr!("cannot create symbolic link %s", to),
            _ if node && kind.is_fifo() => tr!("cannot create fifo %s", to),
            _ if node && !m.is_file() => tr!("cannot create special file %s", to),
            _ => {
                if dst.as_os_str().as_encoded_bytes().ends_with(b"/") && message(&e).is_none() {
                    let e = io::ErrorKind::NotADirectory.into();
                    return failed(e, || tr!("cannot create regular file %s", to));
                }
                tr!("cannot create regular file %s", to)
            }
        };
        failed(e, || what)
    }

    pub fn run(
        &mut self,
        src: &Path,
        dst: &Path,
        mut confirm: impl FnMut(&Existing<'_>) -> io::Result<bool>,
    ) -> io::Result<Outcome> {
        if !self.options.parents {
            return self.operand(src, dst, &mut confirm, false);
        }
        let mut dirs = Vec::new();
        for (from, to) in src.ancestors().skip(1).zip(dst.ancestors().skip(1)) {
            // The preceding directory must exist for a later ".." to resolve.
            // Never apply source metadata to the destination's parent.
            if from.ends_with("..") {
                continue;
            }
            if from.file_name().is_none() {
                break;
            }
            let meta = fs::metadata(from).map_err(|e| {
                let name = bu_quote::diagnostic(from);
                failed(e, || tr!("failed to get attributes of %s", name))
            })?;
            if !meta.is_dir() {
                return Err(cannot(src, failure::stat)(io::ErrorKind::NotADirectory.into()));
            }
            dirs.push((from, to, meta));
        }
        // Keep new parents accessible until their children are in place, and
        // apply source timestamps last. A parent that is there already is no
        // copy, so it stays as it is, which runs of Debian 13's cp do too.
        let mut restore = Vec::new();
        // The tree below them needs some too.
        let open = bu_sys::shell::most_open() / 2;
        let result = (|| {
            for (from, to, meta) in dirs.iter().rev() {
                self.leave_dots(to);
                if let Ok(there) = fs::metadata(to) {
                    if there.is_dir() {
                        let dir = self.enter(to, Enter::Old { follow: true }, id(&there));
                        self.dir = Some(dir.map_err(|e| self.unreached(to, e))?);
                        continue;
                    }
                }
                let made = self.create_directory(from, to, meta);
                let made = made.map_err(cannot(to, |name| tr!("cannot make directory %s", name)))?;
                if let Some(report) = self.options.report {
                    report(from, to, None, Action::Parent)
                }
                // The others are found again by name, and checked.
                let kept = Some(made.dir.clone()).filter(|_| restore.len() < open);
                self.dir = Some(made.dir);
                restore.push((from, to, meta, made.mode, made.id, kept));
            }
            self.leave_dots(dst);
            self.operand(src, dst, &mut confirm, false)
        })();
        self.dir = None;
        // Finish them all, because each can be closed to others until then.
        let mut failure = None;
        for (from, to, meta, mode, id, dir) in restore.into_iter().rev() {
            if let Err(e) = self.leave(from, to, meta, Some(mode), id, dir) {
                failure.get_or_insert(e);
            }
        }
        failure.map_or(result, Err)
    }

    /// The way to a name through `..` is not the last directory of its path.
    fn leave_dots(&mut self, to: &Path) {
        if tree::parent(to).ends_with("..") {
            self.dir = None;
        }
    }

    /// Use when the caller already knows rename would cross devices.
    pub fn cross_device(
        &mut self,
        src: &Path,
        dst: &Path,
        mut confirm: impl FnMut(&Existing<'_>) -> io::Result<bool>,
    ) -> io::Result<Outcome> {
        if self.options.operation != Operation::Move {
            return Err(invalid("expected move options"));
        }
        self.operand(src, dst, &mut confirm, true)
    }

    fn operand(
        &mut self,
        src: &Path,
        dst: &Path,
        confirm: &mut Prompt<'_>,
        cross: bool,
    ) -> io::Result<Outcome> {
        let moving = self.options.operation == Operation::Move;
        let meta = if moving || self.options.follow == Follow::Physical {
            fs::symlink_metadata(src)
        } else {
            fs::metadata(src)
        }
        .map_err(cannot(src, failure::stat))?;
        // A move that is to leave what is there alone has no other reason to fail.
        let keeps = moving && self.options.overwrite == Overwrite::NoClobber;
        if let Some(there) = keeps.then(|| lookup(dst).ok().flatten()).flatten() {
            if !self.respells(src, dst, &meta, &there) {
                return Ok(self.skipped(src, dst));
            }
        }
        if meta.is_dir() {
            if !self.options.recursive {
                return Err(io::ErrorKind::IsADirectory.into());
            }
            self.check_destination(src, &meta, dst, moving)?;
        }
        let copying = !moving && !matches!(self.options.operation, Operation::Install { .. });
        if copying && self.repeated(src, dst, &meta)? {
            let directory = meta.is_dir();
            return Ok(Outcome::Repeated { directory });
        }
        if meta.is_dir() && !moving {
            self.tree(src, dst, Some(confirm))?;
            return Ok(Outcome::Done { backup: None });
        }
        let kind = meta.is_file() || meta.is_symlink();
        if copying
            && self.options.named
            && self.options.force
            && kind
            && src.as_os_str() == dst.as_os_str()
        {
            // cp -bf of a file to itself makes its backup. The backup's name is
            // an ordinary destination, so a link there is written through.
            if let Some(path) = self.backup_name(dst)? {
                let backup = std::mem::replace(&mut self.options.backup, Backup::None);
                let result = self.replace(src, &path, &meta, confirm, cross, None);
                self.options.backup = backup;
                return result;
            }
        }
        let key = match entry(dst) {
            Ok(key) => Some(key),
            // The destination is a directory such as `..`, which replace refuses.
            Err(_) if dst.file_name().is_none() && !dst.as_os_str().is_empty() => None,
            Err(e) => {
                let e = match dst.as_os_str().is_empty() {
                    true => io::ErrorKind::NotFound.into(),
                    false => {
                        if !moving {
                            self.begin(src, dst, None)
                        }
                        e
                    }
                };
                return Err(self.cannot_create(src, dst, &meta, e));
            }
        };
        self.above = key.as_ref().map(|(dir, _)| *dir);
        let done = self.replace(src, dst, &meta, confirm, cross, key);
        self.above = None;
        done
    }

    /// Whether a move of the file with `m` only changes how its name is written.
    fn respells(&self, src: &Path, dst: &Path, m: &Metadata, there: &Metadata) -> bool {
        let moves = self.options.operation == Operation::Move && !self.options.exchange;
        moves && id(m) == id(there) && respelled(src, dst)
    }

    /// Whether cp was given this source before. Another name for the same file
    /// is another source, but a directory is copied twice only through links
    /// that -L or -H follows.
    fn repeated(&mut self, src: &Path, dst: &Path, m: &Metadata) -> io::Result<bool> {
        let place = |path: &Path| -> io::Result<Entry> {
            let name = path.file_name().unwrap_or(path.as_os_str()).to_owned();
            Ok((id(&fs::symlink_metadata(tree::parent(path))?), name))
        };
        if !m.is_dir() {
            let first = !matches!(self.options.backup, Backup::None)
                || self.sources.insert((id(m), place(src)?));
            return Ok(!first);
        }
        // A missing parent is an error of the copy itself.
        let Ok(mut to) = place(dst) else {
            return Ok(false);
        };
        // Path::file_name passes over a final dot.
        if dst.as_os_str().as_encoded_bytes().ends_with(b"/.") {
            to.1.push("/.");
        }
        match self.trees.get(&id(m)) {
            Some((_, first)) if *first == to => Ok(true),
            Some((first, _)) if self.options.follow == Follow::Physical => {
                let (to, from) = (bu_quote::diagnostic(dst), bu_quote::diagnostic(first));
                let text = tr!("will not create hard link %s to directory %s", to, from);
                Err(said(io::ErrorKind::AlreadyExists, text))
            }
            Some(_) => Ok(false),
            None => {
                self.trees.insert(id(m), (dst.to_owned(), to));
                Ok(false)
            }
        }
    }

    /// Refuse a copy that has to be a clone, before anything changes.
    fn refuse_clone(
        &self,
        src: &Path,
        dst: &Path,
        m: &Metadata,
        old: Option<&Metadata>,
    ) -> io::Result<()> {
        let copying = self.options.operation == Operation::Copy;
        if !self.options.clone || !copying || !self.options.opens(m) {
            return Ok(());
        }
        if m.is_file() {
            open(src)?;
        }
        let device = match old {
            Some(old) => old.dev(),
            None => fs::metadata(tree::parent(dst))?.dev(),
        };
        let kind = if device != m.dev() {
            io::ErrorKind::CrossesDevices
        } else if m.is_file() {
            io::ErrorKind::Unsupported
        } else {
            io::ErrorKind::InvalidInput
        };
        let (to, from) = (self.shown(dst), bu_quote::diagnostic(src));
        Err(failed(kind.into(), || {
            tr!("failed to clone %s from %s", to, from)
        }))
    }

    /// Refuse a backup that would take away the source, or what this command
    /// has made. It moves TARGET, which is at DST, to SAVED. WALKING is whether
    /// SRC is part of a tree that is being read. The result is whether SAVED
    /// leads to something.
    fn check_backup(
        &self,
        src: &Path,
        dst: &Path,
        m: &Metadata,
        target: &Metadata,
        saved: &Path,
        walking: bool,
    ) -> io::Result<bool> {
        let old = backup::status(&self.at(saved))?;
        // Only a link can be on the way to a source and go away here. The
        // source of a symbolic link is text, but a tree of them is read.
        let through = |is_link: bool, name: &Path| -> io::Result<bool> {
            Ok(is_link
                && (walking || self.options.operation != Operation::SymbolicLink)
                && leads_through(src, &self.entry(name)?, !m.is_symlink()))
        };
        let lost = match &old {
            Some(old) => {
                id_of(old) == id(m)
                    || same_entry(src, saved)?
                    || through(old.is_symlink(), saved)?
            }
            None => false,
        };
        if lost || through(target.is_symlink(), dst)? {
            let (to, from) = (self.shown(dst), bu_quote::diagnostic(src));
            let text = match self.options.operation {
                Operation::Move => tr!("backing up %s might destroy source;  %s not moved", to, from),
                _ => tr!("backing up %s might destroy source;  %s not copied", to, from),
            };
            return Err(said(io::ErrorKind::InvalidInput, text));
        }
        let Some(old) = old else {
            return Ok(false);
        };
        match self.found(saved)? {
            // The only copy of what was at DST before this command, or a file of the same tree that
            // the disk does not tell from it.
            Some((Kind::Backup, _) | (Kind::Copy, false)) => {
                return Err(just_created(src, &self.name(dst)))
            }
            Some((Kind::Operand, _)) => return Err(invalid("backup would overwrite an operand")),
            Some((Kind::Copy, true)) | None => {}
        }
        if id_of(&old) == id(target) || id_of(&old) == id(&fs::symlink_metadata(src)?) {
            return Err(invalid("backup would overwrite an operand"));
        }
        Ok(true)
    }

    /// Refuse what would go into the place of something that this command has made. Under the same
    /// name, a tree can go into an earlier one.
    fn check_made(&self, src: &Path, dst: &Path, operand: bool) -> io::Result<()> {
        // A stage is a new directory of our own, and has nothing that could be replaced.
        if self.stage.is_none() {
            if matches!(self.options.backup, Backup::Numbered) {
                return Ok(());
            }
            match self.found(dst)? {
                None | Some((Kind::Copy | Kind::Backup, true)) => return Ok(()),
                Some((Kind::Operand, true)) if !operand => return Ok(()),
                _ => {}
            }
        }
        // A file under its own name is no second source for it.
        if operand && same_entry(src, dst)? {
            return Err(same_file(src, &self.name(dst)));
        }
        Err(just_created(src, &self.name(dst)))
    }

    /// An option keeps what is at `dst`, and --debug says so.
    fn skipped(&self, src: &Path, dst: &Path) -> Outcome {
        if let Some(report) = self.options.report.filter(|_| self.options.debug) {
            report(src, &self.name(dst), None, Action::Skipped)
        }
        Outcome::Skipped
    }

    fn replace(
        &mut self,
        src: &Path,
        dst: &Path,
        m: &Metadata,
        confirm: &mut Prompt<'_>,
        cross: bool,
        operand: Option<Entry>,
    ) -> io::Result<Outcome> {
        let opts = &self.options;
        let moving = opts.operation == Operation::Move;
        // A directory that this copy has made is empty until it puts something there. If
        // something is there all the same, nothing can be made in its place, and it is looked at.
        let vacant = self.new.is_some()
            && opts.operation == Operation::Copy
            && opts.report.is_none()
            && (m.is_file() || m.is_symlink());
        let old = match vacant {
            true => None,
            false => lookup(dst).map_err(cannot(&self.name(dst), failure::stat))?,
        };
        let validate_link = || -> io::Result<()> {
            if opts.operation == Operation::SymbolicLink
                && src.is_relative()
                && id(&fs::metadata(tree::parent(dst))?) != id(&fs::metadata(".")?)
            {
                if matches!(opts.backup, Backup::None) {
                    self.begin(src, dst, None);
                }
                return Err(said(
                    io::ErrorKind::InvalidInput,
                    tr!("%s: can make relative symbolic links only in current directory", plain(dst)),
                ));
            }
            Ok(())
        };
        if old.is_none() {
            validate_link()?
        }
        if let Some(there) = &old {
            if self.respells(src, dst, m, there) {
                fs::rename(src, dst).map_err(|e| self.cannot_create(src, dst, m, e))?;
                // Linux leaves such a name as it is, and a Mac does where the disk has only one
                // way to write it.
                if respelled(src, dst) {
                    return Err(same_file(src, &self.name(dst)));
                }
                if let Some(report) = opts.report {
                    report(src, &self.name(dst), None, Action::Rename);
                }
                return Ok(Outcome::Done { backup: None });
            }
        }
        // A file with one name comes once, unless links lead to it again. The
        // last name of one whose other names have moved can still have a copy.
        let again = m.nlink() > 1 || opts.follow != Follow::Physical;
        // What is there keeps its contents, so it stays the file that it is.
        let kept = opts.operation == Operation::AttributesOnly
            && !opts.remove_destination
            && old.is_some()
            && opts.opens(m);
        let mut first = if opts.preserve.links && !kept {
            match self.links.get(&id(m)) {
                Some((p, expected)) if lookup(p)?.as_ref().map(id) == Some(*expected) => {
                    Some(p.clone())
                }
                _ => None,
            }
        } else {
            None
        };
        if old.is_none() && first.is_none() {
            self.refuse_clone(src, dst, m, None)?;
        }
        let mut backup = None;
        // Held until the backup of a move that fails has its first name again.
        let mut caught = None;
        if let Some(target) = &old {
            let through = target.is_symlink()
                && !opts.remove_destination
                && matches!(opts.operation, Operation::Copy | Operation::AttributesOnly)
                && opts.opens(m)
                && first.is_none()
                && matches!(opts.backup, Backup::None);
            // What the link leads to, which a copy would write to.
            let resolve = || {
                let name = || tr!("not writing through dangling symlink %s", self.shown(dst));
                fs::metadata(dst).map_err(|e| match e.kind() {
                    io::ErrorKind::NotFound => {
                        self.begin(src, dst, None);
                        said(e.kind(), name())
                    }
                    _ => cannot(&self.name(dst), failure::stat)(e),
                })
            };
            if through && matches!(opts.overwrite, Overwrite::NoClobber | Overwrite::Refuse) {
                resolve()?;
            }
            match opts.overwrite {
                Overwrite::NoClobber => return Ok(self.skipped(src, dst)),
                Overwrite::Refuse => {
                    let text = tr!("not replacing %s", self.shown(dst));
                    return Err(said(io::ErrorKind::AlreadyExists, text));
                }
                _ => (),
            }
            if let Operation::Install { mode, owner, group } = opts.operation {
                if opts.compare
                    && m.is_file()
                    && target.is_file()
                    && m.len() == target.len()
                    && mode == target.mode() & 0o7777
                    && target.uid() == owner.unwrap_or_else(|| bu_sys::user_ids().1)
                    && target.gid() == group.unwrap_or_else(bu_sys::effective_gid)
                    && identical(src, dst, m.len()).unwrap_or(false)
                {
                    return Ok(Outcome::Skipped);
                }
            }
            // Check the entry before following a possibly dangling link, and
            // before prompting, backing up or staging a hard-linked payload.
            let own = through && self.made_links.contains(&id(target));
            if !own {
                self.check_made(src, dst, operand.is_some())?;
            }
            let resolved = if through { Some(resolve()?) } else { None };
            let dest = resolved.as_ref().unwrap_or(target);
            // A move with a backup only renames the two.
            let aside = moving && !matches!(opts.backup, Backup::None);
            let old_enough = opts.update
                && !m.is_dir()
                && first.is_none()
                && (m.mtime(), m.mtime_nsec()) <= (dest.mtime(), dest.mtime_nsec());
            if dest.is_dir() != m.is_dir() && !aside && !opts.exchange {
                if old_enough {
                    return Ok(self.skipped(src, dst));
                }
                if dest.is_dir() && !moving && !matches!(opts.backup, Backup::None) {
                    let linking = matches!(
                        opts.operation,
                        Operation::HardLink | Operation::SymbolicLink
                    );
                    let kind = match opts.opens(m) && !linking {
                        true => io::ErrorKind::IsADirectory,
                        false => io::ErrorKind::AlreadyExists,
                    };
                    return Err(self.cannot_create(src, dst, m, kind.into()));
                }
                if moving && fs::metadata(src).is_ok_and(|referent| id(&referent) == id(target)) {
                    return Err(same_file(src, &self.name(dst)));
                }
                return Err(directory_conflict(src, &self.name(dst), m.is_dir()));
            }
            // Replacing the referent with its own link loses the payload.
            // A backup moves that payload aside before publication.
            if m.is_symlink()
                && matches!(opts.backup, Backup::None)
                && fs::metadata(src).is_ok_and(|referent| id(&referent) == id(target))
                // Another hard link only helps if the symlink uses that other entry.
                && !(moving && target.nlink() > 1 && !same_entry(&fs::canonicalize(src)?, dst)?)
            {
                if opts.operation == Operation::HardLink {
                    return Ok(Outcome::Skipped);
                }
                return Err(same_file(src, &self.name(dst)));
            }
            let source = fs::symlink_metadata(src)?;
            if opts.operation == Operation::HardLink && id(target) == id(m) {
                return Ok(Outcome::Skipped);
            }
            // Unlinking or renaming a distinct hard link leaves the source name intact.
            // Never apply this exception to a followed symlink or a path alias.
            let split_link = (opts.remove_destination
                || !matches!(opts.backup, Backup::None)
                || matches!(opts.operation, Operation::Install { .. }))
                && source.is_file()
                && source.nlink() > 1
                && id(&source) == id(target)
                && !same_entry(src, dst)?;
            if !split_link && (id(dest) == id(m) || id(target) == id(&source)) {
                return Err(same_file(src, &self.name(dst)));
            }
            if opts.operation == Operation::Copy
                && !opts.remove_destination
                && (m.is_file() || (!opts.recursive && stream(m)))
                && !dest.is_file()
                && !stream(dest)
                && matches!(opts.backup, Backup::None)
            {
                return Err(io::ErrorKind::Unsupported.into());
            }
            if old_enough {
                return Ok(self.skipped(src, dst));
            }
            if own {
                return Err(through_own(src, &self.name(dst)));
            }
            validate_link()?;
            let interactive = opts.overwrite == Overwrite::Interactive;
            let asks = moving
                && opts.overwrite == Overwrite::Replace
                && !opts.force
                && bu_sys::isatty_fd(0);
            let path = dst.as_os_str().as_encoded_bytes();
            let protected = (interactive || asks)
                && !dest.is_symlink()
                && bu_sys::user_ids().1 != 0
                && bu_sys::check_access(path, bu_sys::Access::WRITE).is_err();
            if interactive || protected {
                let question = Existing {
                    name: &self.name(dst),
                    status: dest,
                    protected,
                };
                // While the user thinks, a signal ends the program at once.
                self.idle.take();
                if !confirm(&question)? {
                    return Ok(self.skipped(src, dst));
                }
            }
            if !moving
                && self
                    .links
                    .get(&id(m))
                    .is_some_and(|(_, out)| *out == id(target))
                && first.is_some()
            {
                return Ok(Outcome::Skipped);
            }
            if first.is_none() {
                self.refuse_clone(src, dst, m, Some(dest))?;
            }
            if moving && operand.is_none() {
                // The system keeps the names `.` and `..`, and the root.
                const EBUSY: i32 = 16;
                return Err(io::Error::from_raw_os_error(EBUSY));
            }
            backup = loop {
                let Some(path) = self.backup_name(dst)? else {
                    break None;
                };
                // The backup of last time does not come back after a failure, so
                // find an unreadable source now.
                let linking = matches!(
                    opts.operation,
                    Operation::HardLink | Operation::SymbolicLink
                );
                if !moving && !linking && m.is_file() && first.is_none() {
                    open(src)?;
                }
                let taken = self.check_backup(src, dst, m, target, &path, operand.is_none())?;
                if moving && caught.is_none() {
                    caught = Some(self.catch()?);
                }
                // A staged hard link must follow its first output through
                // the backup rename.
                let follows = match &first {
                    Some(previous) => same_entry(previous, dst)?,
                    None => false,
                };
                match self.set_aside(dst, &path, taken) {
                    // Another program has taken the name. A numbered backup gets the next one.
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                    saved => saved.map_err(cannot(&self.name(dst), failure::back_up))?,
                }
                if follows {
                    first = Some(path.clone());
                }
                break Some(path);
            };
        }
        // From here on a file at the destination of a move is another program's, which the
        // move must not replace: there was none before, or it has its backup.
        let alone = moving && (old.is_none() || backup.is_some());
        let result = if opts.exchange {
            let done = bu_sys::storage::exchange(src, dst).map(|()| false);
            done.map_err(|e| {
                let (from, to) = (bu_quote::diagnostic(src), self.shown(dst));
                failed(e, || tr!("cannot exchange %s and %s", from, to))
            })
        } else if moving {
            let held = caught.clone();
            let moved = self.move_file(src, dst, m, cross, first.as_deref(), alone, held);
            let came = |e: &io::Error| {
                e.kind() == io::ErrorKind::AlreadyExists && matches!(lookup(dst), Ok(Some(_)))
            };
            if alone && moved.as_ref().is_err_and(came) {
                // That file is the destination now, found anew, and the backup of the first
                // one stays.
                drop(caught);
                return self.replace(src, dst, m, confirm, cross, operand);
            }
            moved
        } else {
            let existing = old.as_ref().filter(|_| backup.is_none());
            self.made.set(None);
            let made = self.leaf(src, dst, m, existing, first.as_deref(), backup.as_deref());
            self.input.take();
            if vacant && matches!(&made, Err(e) if e.kind() == io::ErrorKind::AlreadyExists) {
                self.new = None;
                return self.replace(src, dst, m, confirm, cross, operand);
            }
            if operand.is_none() && self.inside.is_some() {
                self.note(dst, Kind::Copy, old.is_some() && backup.is_none())?;
            }
            made.map(|()| false)
        };
        let remove_source = match (result, &backup) {
            (Err(e), Some(path)) => return Err(self.give_back(path, dst).err().unwrap_or(e)),
            (result, _) => result?,
        };
        if let Some(caught) = caught {
            self.rest(caught, m);
        }
        let links = self.options.preserve.links && again && !m.is_dir() && first.is_none();
        let asked = operand.is_some() || links || self.options.report.is_some();
        // Publication can succeed even if something later fails.
        let out = asked.then(|| match self.options.exchange {
            // A path that ends with a slash does not lead to a file that took the place
            // of a directory.
            true => Ok(m.clone()),
            false => fs::symlink_metadata(dst),
        });
        if let Some((dir, name)) = &operand {
            let is_stream = matches!(&out, Some(Ok(out)) if {
                let through =
                    out.is_symlink() && !m.is_symlink() && self.options.operation == Operation::Copy;
                match through {
                    true => fs::metadata(dst).is_ok_and(|out| stream(&out)),
                    false => stream(out),
                }
            });
            if !is_stream || moving || self.options.recursive {
                let before = old.is_some() && backup.is_none();
                let mut names = self.names.borrow_mut();
                names.folder(*dir).made(name, Kind::Operand, before);
            }
        }
        let linked = m.is_symlink()
            || matches!(
                self.options.operation,
                Operation::HardLink | Operation::SymbolicLink
            );
        if (self.options.keep_directory_symlink || self.options.meets) && linked {
            let made = fs::symlink_metadata(dst)?;
            if made.is_symlink() {
                self.made_links.insert(id(&made));
            }
        }
        let Some(out) = out.transpose()? else {
            return Ok(Outcome::Done { backup });
        };
        if remove_source {
            if m.is_dir() {
                // This and the copy have told of each name in it.
                return self.remove_tree(src, m).map(|()| Outcome::Done { backup });
            }
            fs::remove_file(src).map_err(cannot(src, failure::remove))?
        }
        let symbolic = self.options.operation == Operation::SymbolicLink;
        if links && (symbolic || !out.is_symlink() || m.is_symlink()) {
            self.links.insert(id(m), (dst.to_owned(), id(&out)));
            self.copies.insert(id(&out));
            if self.stage.is_some() {
                self.staged.push(id(m));
            }
        }
        // A move to another file system tells of a file once, and not of its other names.
        let crossing = remove_source || self.stage.is_some();
        let is_named = crossing && first.is_some();
        if let Some(report) = self.options.report.filter(|_| !is_named) {
            let action = if crossing {
                Some(Action::CrossDevice)
            } else if self.options.exchange {
                Some(Action::Exchange)
            } else {
                moving.then_some(Action::Rename)
            };
            // A copy was told of when it began.
            if let Some(action) = action {
                let saved = backup.as_deref().map(|path| self.name(path));
                report(src, &self.name(dst), saved.as_deref(), action);
            }
            let copied = remove_source
                || matches!(
                    self.options.operation,
                    Operation::Copy | Operation::Install { .. }
                );
            if self.options.debug && copied && m.is_file() && first.is_none() {
                let zeros = self.holes(m);
                report(src, dst, None, Action::Method { zeros });
            }
        }
        if let Some(report) = self.options.report.filter(|_| remove_source) {
            report(src, src, None, Action::Removed);
        }
        Ok(Outcome::Done { backup })
    }

    /// Give the old file its name back after an error. If it keeps that of its backup, a later
    /// source must not replace it: it is the only copy of what was there.
    fn give_back(&mut self, saved: &Path, dst: &Path) -> io::Result<()> {
        let back = self.put_back(saved, dst);
        match back {
            Ok(true) => self.moved(saved, &self.entry(dst)?, false),
            _ => self.note(saved, Kind::Backup, true)?,
        }
        back.map(|_| ())
    }

    /// Give the old file its name back, but not in the place of a file that
    /// another program has put there, and say whether it has the name. A copy can have left
    /// a part of itself there.
    fn put_back(&self, saved: &Path, dst: &Path) -> io::Result<bool> {
        let (from, to) = (self.at(saved), self.at(dst));
        let there = match self.options.operation {
            Operation::Move => None,
            _ => backup::status(&to)?,
        };
        let back = match there {
            Some(there) if self.made.get() != Some(id_of(&there)) => return Ok(false),
            Some(_) => from.rename(&to),
            None => backup::move_new(&from, &to),
        };
        match back {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(false),
            back => back.map(|()| true),
        }
    }

    /// Note what this copy has made at `dst`, if there is a backup to put back in its place.
    fn has_made(&self, dst: &Path) {
        if !matches!(self.options.backup, Backup::None) {
            let made = self.at(dst).status().ok();
            self.made.set(made.as_ref().map(id_of));
        }
    }

    /// Whether to look for zeros to skip.
    fn holes(&self, m: &Metadata) -> bool {
        m.is_file()
            && match self.options.sparse {
                Sparse::Auto => m.blocks().saturating_mul(512) < m.len(),
                Sparse::Always => true,
                Sparse::Never => false,
            }
    }

    /// Say with -v that the old file at `dst` is gone.
    fn removed(&self, dst: &Path) {
        if let Some(report) = self.options.report.filter(|_| self.stage.is_none()) {
            report(dst, dst, None, Action::Removed);
        }
    }

    /// Say with -v that a copy begins, which can take long or fail.
    fn begin(&self, src: &Path, dst: &Path, backup: Option<&Path>) {
        if let Some(report) = self.options.report.filter(|_| self.stage.is_none()) {
            let saved = backup.map(|path| self.name(path));
            report(src, &self.name(dst), saved.as_deref(), Action::Copy);
        }
    }

    /// Open the source with `m` for its data.
    fn open(&self, src: &Path, m: &Metadata) -> io::Result<File> {
        if !m.is_file() {
            return open(src);
        }
        // Nobody waits for a FIFO that has come in between.
        let input = whole(src).open_read(true, false).map_err(unopened(src))?;
        // Where links are not followed, one can still have come in between.
        if self.options.follow == Follow::Physical {
            let from = input.metadata().map_err(cannot(src, failure::stat))?;
            if id(&from) != id(m) {
                let from = bu_quote::diagnostic(src);
                let text = tr!("%s was replaced before it was copied", from);
                return Err(said(io::ErrorKind::Other, text));
            }
        }
        Ok(input)
    }

    fn leaf(
        &self,
        src: &Path,
        dst: &Path,
        m: &Metadata,
        existing: Option<&Metadata>,
        first: Option<&Path>,
        backup: Option<&Path>,
    ) -> io::Result<()> {
        let mut new = OnceCell::new();
        let made = self.make(src, dst, m, existing, first, backup, &new);
        let Some(new) = new.take() else {
            return made;
        };
        let refused = |e| self.cannot_create(src, dst, m, e);
        let begin = || self.begin(src, dst, backup);
        self.publish(new, dst, made, refused, begin)
    }

    /// Make the copy. What replaces a file is made beside it, and `new` then says where.
    #[allow(clippy::too_many_arguments)]
    fn make(
        &self,
        src: &Path,
        dst: &Path,
        m: &Metadata,
        existing: Option<&Metadata>,
        first: Option<&Path>,
        backup: Option<&Path>,
        new: &OnceCell<Beside>,
    ) -> io::Result<()> {
        let begin = || {
            if new.get().is_none() {
                self.begin(src, dst, backup)
            }
        };
        let hindered = |e| match new.get() {
            Some(new) => self.hindered(new, dst, e),
            None => e,
        };
        let complete = || {
            if let Some(new) = new.get() {
                new.complete.set(true)
            }
        };
        let exists = existing.is_some();
        let operation = self.options.operation;
        let refused = |e| self.cannot_create(src, dst, m, hindered(e));
        if matches!(operation, Operation::HardLink | Operation::SymbolicLink) {
            if exists {
                if !self.options.force
                    && !self.options.remove_destination
                    && self.options.overwrite != Overwrite::Interactive
                {
                    begin();
                    return Err(refused(io::ErrorKind::AlreadyExists.into()));
                }
            }
            let out = match exists {
                true => self.place(new, dst, self.options.remove_destination, false, false)?,
                false => dst,
            };
            begin();
            return if let Some(path) = first {
                self.link(path, out)
            } else if operation == Operation::SymbolicLink {
                self.at(out).symlink(src.as_os_str()).map_err(refused)?;
                complete();
                self.has_made(out);
                // The new link takes the times of the source, and nothing else of it.
                if self.options.preserve.timestamps {
                    let to = Target::link(self.at(out), out);
                    to.set_times((m.atime(), m.atime_nsec()), (m.mtime(), m.mtime_nsec()))
                        .map_err(|e| {
                            failed(e, || tr!("preserving times for %s", self.shown(dst)))
                        })?;
                }
                return Ok(());
            } else if !m.is_symlink() && src.is_symlink() {
                self.link(&fs::canonicalize(src)?, out)
            } else {
                self.link(src, out)
            }
            .map(|()| complete())
            .map_err(refused);
        }
        if operation == Operation::AttributesOnly && self.options.opens(m) && first.is_none() {
            // The reference needs a source that it can read here too.
            open(src)?;
            if !exists || self.options.remove_destination {
                let out = match exists {
                    true => self.place(new, dst, true, false, false)?,
                    false => dst,
                };
                begin();
                let (to, made) = self.new_file(src, out, m).map_err(refused)?;
                complete();
                return self.finish(src, &to, m, made);
            }
            begin();
            if self.finished(None) {
                return Ok(());
            }
            let to = Target::existing(self.at(dst), dst).map_err(|e| self.unreached(dst, e))?;
            return self.finish(src, &to, m, None);
        }
        if operation == Operation::AttributesOnly
            && exists
            && first.is_none()
            && !self.options.remove_destination
            && !(self.options.force && m.is_symlink())
        {
            // A link or a special file would take the place of the old contents.
            return Err(refused(io::ErrorKind::AlreadyExists.into()));
        }
        let replace = self.options.remove_destination
            || (self.options.preserve.links
                && existing.is_some_and(|target| {
                    target.is_file() && (target.nlink() > 1 || self.copies.contains(&id(target)))
                }))
            || first.is_some()
            || m.is_symlink()
            || matches!(self.options.operation, Operation::Install { .. });
        if let Some(path) = first {
            let out = match exists {
                true => self.place(new, dst, true, false, false)?,
                false => dst,
            };
            begin();
            self.link(path, out).map_err(|e| {
                let (to, from) = (self.shown(dst), self.shown(path));
                failed(hindered(e), || tr!("cannot create hard link %s to %s", to, from))
            })?;
            complete();
            return Ok(());
        }
        let (to, made) = if m.is_symlink() {
            let link = fs::read_link(src).map_err(cannot(src, |name| tr!("cannot read symbolic link %s", name)))?;
            let out = match exists {
                true => self.place(new, dst, true, false, false)?,
                false => dst,
            };
            begin();
            self.at(out).symlink(link.as_os_str()).map_err(refused)?;
            self.has_made(out);
            (Target::link(self.at(out), out), None)
        } else if self.options.recursive && !self.options.copy_contents && !m.is_file() {
            let out = match exists {
                true => self.place(new, dst, true, false, false)?,
                false => dst,
            };
            begin();
            let (permissions, made) = self.new_mode(src, out, m);
            let kind = m.mode() & bu_sys::S_IFMT;
            let node = self.at(out).make_node(kind | permissions, m.rdev());
            node.map_err(refused)?;
            self.has_made(out);
            if self.finished(made) {
                complete();
                return Ok(());
            }
            let to = Target::node(self.at(out), out, m).map_err(|e| self.unreached(dst, e))?;
            self.unlisted(&to);
            (to, made)
        } else {
            if !m.is_file() && !stream(m) {
                // The system refuses to open a socket, and says why.
                return open(src).and(Err(io::ErrorKind::Unsupported.into()));
            }
            let replace = exists && replace;
            if !replace {
                begin()
            }
            let input = self.input.borrow().clone();
            let input = match input {
                Some(input) => input,
                None => {
                    let input = Rc::new(self.open(src, m)?);
                    if m.is_file() {
                        self.input.replace(Some(input.clone()));
                    }
                    input
                }
            };
            let mut out = dst;
            if replace {
                out = self.place(new, dst, true, false, true)?;
            }
            let transfer = |input: &File, output: &File, holes| {
                let mut buffer = self.buffer.borrow_mut();
                buffer.resize(BUFFER, 0);
                let go_on = || {
                    self.caught
                        .as_ref()
                        .map_or(Ok(()), |caught| caught.check())?;
                    new.get().map_or(Ok(()), Beside::check)
                };
                let size = Some(m.len()).filter(|_| m.is_file());
                // The report of --debug says that the kernel does not do it. A copy without
                // holes needs each zero written, where the kernel can leave out what is a hole
                // or was never written.
                let opts = &self.options;
                let kernel = !opts.apart && !opts.debug && opts.sparse != Sparse::Never;
                let ways = Ways {
                    holes,
                    size,
                    kernel,
                };
                transfer(input, output, ways, &mut buffer, go_on).map_err(|(reading, e)| {
                    failed(e, || match reading {
                        true => tr!("error reading %s", bu_quote::diagnostic(src)),
                        false => tr!("error writing %s", self.shown(dst)),
                    })
                })
            };
            let (to, made) = if exists && !replace {
                match self.at(dst).open_write() {
                    Ok(file) => {
                        let target = file.metadata()?;
                        if id(&target) == id(m) {
                            return Err(invalid(tr!("invalid destination")));
                        }
                        if stream(&target) {
                            return transfer(&input, &file, false);
                        }
                        if !target.is_file() {
                            return Err(invalid(tr!("invalid destination")));
                        }
                        let to = Target::new(dst, file.into());
                        if self.options.preserve.mode {
                            self.close(&to, &target);
                        }
                        to.file()?.set_len(0)?;
                        (to, None)
                    }
                    Err(_) if self.options.force => {
                        out = self.place(new, dst, true, true, true)?;
                        self.new_file(src, out, m).map_err(refused)?
                    }
                    Err(e) => return Err(refused(e)),
                }
            } else {
                self.new_file(src, out, m).map_err(refused)?
            };
            transfer(&input, to.file()?, self.holes(m))?;
            match &self.options.strip {
                None => (to, made),
                Some(program) => {
                    let old = to.metadata()?;
                    drop(to);
                    self.strip(program, out)?;
                    self.has_made(out);
                    let to = Target::stripped(self.at(out), out, &old);
                    (to.map_err(|e| self.unreached(dst, e))?, made)
                }
            }
        };
        complete();
        self.finish(src, &to, m, made)
    }

    /// Where what replaces the file at `dst` is made. `removes` is whether -v says that the old
    /// file goes, and `begun` whether it has named the copy by now.
    fn place<'a>(
        &self,
        new: &'a OnceCell<Beside>,
        dst: &Path,
        removes: bool,
        begun: bool,
        contents: bool,
    ) -> io::Result<&'a Path> {
        let beside = self.beside(dst, removes, begun, contents)?;
        Ok(&new.get_or_init(|| beside).path)
    }

    /// Run the program of install -s, and leave no file where it fails.
    fn strip(&self, program: &OsStr, dst: &Path) -> io::Result<()> {
        let mut name = OsString::new();
        if dst.as_os_str().as_encoded_bytes().starts_with(b"-") {
            name.push("./");
        }
        name.push(dst);
        let failed = tr!("strip process terminated abnormally");
        let text = match Command::new(program).arg(name).status() {
            Ok(status) if status.success() => return Ok(()),
            Ok(_) => failed,
            Err(e) => {
                let program = tr!("cannot run %s", bu_quote::diagnostic(program));
                text!("%s: %s\n%s", program, e, failed)
            }
        };
        let _ = self.at(dst).remove(false);
        Err(said(io::ErrorKind::Other, text))
    }

    /// The mode to make a new file with, and the one for when it is complete, if
    /// that is another and not the source's.
    fn new_mode(&self, src: &Path, dst: &Path, m: &Metadata) -> (u32, Option<u32>) {
        let opts = &self.options;
        if opts.preserve.mode || matches!(opts.operation, Operation::Install { .. }) {
            return (0o600, None);
        }
        let mode = self.source_mode(src, m);
        // An attribute needs a file that its owner can write to.
        if !self.closed() && (opts.preserve.xattr == Xattr::No || mode & 0o200 != 0) {
            return (mode, None);
        }
        (0o600, Some(self.allowed(dst, mode)))
    }
    fn new_file<'a>(
        &self,
        src: &Path,
        dst: &'a Path,
        m: &Metadata,
    ) -> io::Result<(Target<'a>, Option<u32>)> {
        let known = self.known(src, m);
        let (mode, made) = match known.mode {
            Some(mode) => (mode, None),
            None => self.new_mode(src, dst, m),
        };
        let file = self.at(dst).create_new(mode)?;
        self.has_made(dst);
        let held = Held::from(file);
        if let Some(new) = self
            .new
            .as_ref()
            .filter(|new| new.unlisted && new.habit.get().is_none())
        {
            let first = held.metadata()?;
            new.habit.set(Some(Habit {
                owner: (first.uid(), first.gid()),
                kept: first.mode() & 0o7777 == mode & !self.umask,
            }));
        }
        let mut to = Target::made(dst, held.into());
        to.known = known;
        self.unlisted(&to);
        Ok((to, made))
    }

    fn link(&self, path: &Path, dst: &Path) -> io::Result<()> {
        whole(path).link_to(&self.at(dst))
    }
}

/// A name that is looked up from the start.
fn whole(path: &Path) -> Place<'_> {
    Place {
        parent: None,
        name: path,
    }
}

/// A directory that this copy has made and is still filling.
#[derive(Default)]
struct New {
    /// Whether nothing in it gets an access control list from it.
    unlisted: bool,
    /// How the first new file in it came out, which holds for the others too.
    habit: Cell<Option<Habit>>,
}
#[derive(Clone, Copy)]
struct Habit {
    owner: (u32, u32),
    /// It got the mode that was asked for, less the umask.
    kept: bool,
}

#[derive(Clone, Copy)]
enum Enter {
    /// Names in it are used, and nothing else.
    Old { follow: bool },
    /// It gets its attributes through the handle too.
    New,
}

/// A new directory: its mode when it is complete, and a handle on it.
struct Made {
    mode: u32,
    id: Id,
    dir: Rc<Held>,
    new: Rc<New>,
}

const BUFFER: usize = 1 << 16;

struct Ways {
    /// Look for zeros to skip.
    holes: bool,
    /// Of a regular file, whose end is where a call that comes to it finds less than there is
    /// room for.
    size: Option<u64>,
    /// The kernel may copy the data, and a file system may let the copy share them.
    kernel: bool,
}

/// Let the kernel copy a file of SIZE bytes, which saves the way through our memory. Return
/// how much that was, and whether it was all. The rest, and every error, is for `transfer`,
/// because both files stand behind what was copied.
fn hand_over(
    input: &File,
    output: &File,
    size: u64,
    go_on: &impl Fn() -> io::Result<()>,
) -> io::Result<(u64, bool)> {
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (input, output, size, go_on);
        Ok((0, false))
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsFd;
        let mut length = 0;
        /// A signal is seen between two calls.
        const PIECE: usize = 1 << 24;
        // Some files of the kernel say that they are empty.
        while size != 0 {
            go_on()?;
            match bu_sys::storage::copy_up_to(PIECE, input, output.as_fd()) {
                Ok(count @ 1..) => {
                    length += count as u64;
                    if count < PIECE && length == size {
                        return Ok((length, true));
                    }
                }
                _ => break,
            }
        }
        Ok((length, false))
    }
}

/// How many bytes at the start are blocks of zeros, or are blocks that are not.
fn run(bytes: &[u8], zeros: bool) -> usize {
    let blocks = bytes.chunks(4096);
    blocks
        .take_while(|block| block.iter().all(|b| *b == 0) == zeros)
        .map(<[u8]>::len)
        .sum()
}

/// What a test does to the source ahead of each call that asks it or reads it.
fn step() {
    #[cfg(test)]
    changing::step();
}

/// Where the data behind a hole begin, which need not be read. It is AT where the system knows of none.
/// The source can change at any time, so only what it is at this moment counts.
fn next_data(file: &File, at: u64) -> u64 {
    #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "breenix"))]
    {
        let ask = || {
            step();
            bu_sys::seek_extent(file, at, false)
        };
        let state = || {
            step();
            let m = file.metadata().ok()?;
            let times = (m.mtime(), m.mtime_nsec(), m.ctime(), m.ctime_nsec());
            Some((m.len(), times))
        };
        match ask() {
            // Blocks are compared with zero as they lie in the file.
            Ok(Some(data)) => return (data / 4096 * 4096).max(at),
            // A hole at the end and no more file have the same answer, and the size comes from
            // another call. Both hold together only if nothing has changed the file around them.
            Ok(None) => {
                let before = state();
                if matches!(ask(), Ok(None)) && state() == before {
                    return before.map_or(at, |(size, _)| size.max(at));
                }
            }
            Err(_) => {}
        }
    }
    let _ = file;
    at
}

// Only seek over holes, and over blocks that were read and are zero, so that holes are kept
// on every file system, and a hole that was full of data can become one. A seek
// beyond EOF does not extend a file, so explicitly size a trailing hole.
// An error says whether it came from reading.
fn transfer(
    mut input: &File,
    mut output: &File,
    ways: Ways,
    buffer: &mut [u8],
    go_on: impl Fn() -> io::Result<()>,
) -> Result<(), (bool, io::Error)> {
    let writing = |e| (false, e);
    let Ways {
        holes,
        size,
        kernel,
    } = ways;
    let mut length = 0;
    if let Some(size) = size.filter(|_| kernel && !holes) {
        let done;
        (length, done) = hand_over(input, output, size, &go_on).map_err(|e| (true, e))?;
        if done {
            return Ok(());
        }
    }
    // Zeros that the output is still to be moved over, and whether the source may have a hole here.
    let mut skip = 0;
    let mut ask = holes && input.stream_position().is_ok_and(|at| at == 0);
    let known = ask;
    // Where the last read ended.
    let mut met = length;
    loop {
        go_on().map_err(|e| (true, e))?;
        if ask {
            let data = next_data(input, length);
            skip += data - length;
            length = data;
            step();
            input.seek(SeekFrom::Start(length)).map_err(|e| (true, e))?;
        }
        step();
        let count = match input.read(buffer) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            result => result.map_err(|e| (true, e))?,
        };
        if count == 0 {
            // The source can have become shorter since. The data that were read stay, but no zeros behind
            // both them and its end do. In /proc and of a device, the size says nothing.
            if skip > 0 && (length > met || size >= Some(length)) {
                step();
                let now = input.metadata().map_err(|e| (true, e))?.len();
                length = now.clamp(length - skip, length);
            }
            break;
        }
        length += count as u64;
        met = length;
        let bytes = &buffer[..count];
        let last = Some(length) == size && count < buffer.len();
        if !holes {
            output.write_all(bytes).map_err(writing)?;
            if last {
                break;
            }
            continue;
        }
        let mut rest = bytes;
        while !rest.is_empty() {
            let zeros = run(rest, true);
            skip += zeros as u64;
            rest = &rest[zeros..];
            let data = run(rest, false);
            if data > 0 {
                if skip > 0 {
                    output
                        .seek(SeekFrom::Current(skip as i64))
                        .map_err(writing)?;
                    skip = 0;
                }
                output.write_all(&rest[..data]).map_err(writing)?;
                rest = &rest[data..];
            }
        }
        // A whole piece of zeros can be the start of a hole.
        ask = known && skip >= count as u64;
        if last {
            break;
        }
    }
    if holes {
        output.set_len(length).map_err(writing)?
    }
    Ok(())
}
