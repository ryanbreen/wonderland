//! One engine per invocation. Pass final destination names (including the
//! basename when targeting a directory). As with bu-walk, callers must keep
//! the trees stable against concurrent renames during path-based operations.
#![forbid(unsafe_code)]
mod attributes;
mod backup;
mod failure;
mod tree;
pub use attributes::Xattr;
pub use backup::Backup;
pub use bu_walk::Follow;
pub use failure::message;
use failure::{cannot, failed, said};
use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{
            self as unix, DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt,
        },
    },
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Default, Debug)]
pub struct Preserve {
    /// With the access lists, which refine the mode.
    pub mode: bool,
    pub ownership: bool,
    pub timestamps: bool,
    pub links: bool,
    pub xattr: Xattr,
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
        xattr: Xattr::Silent,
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
    CrossDevice,
    Parent,
    /// The old destination went away first, or the source of a move last.
    Removed,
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
    pub remove_destination: bool,
    pub one_file_system: bool,
    pub copy_contents: bool,
    pub report: Option<Report>,
    /// Told of what a copy could not keep, while the copy goes on.
    pub warn: fn(&str),
    /// Also report how data were copied.
    pub debug: bool,
    /// Only clone, which this engine does not do.
    pub clone: bool,
    pub parents: bool,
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
}
impl Default for Options {
    fn default() -> Self {
        Self {
            compare: false,
            rename_only: false,
            remove_destination: false,
            one_file_system: false,
            copy_contents: false,
            report: None,
            warn: |_| {},
            debug: false,
            clone: false,
            parents: false,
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
        }
    }
}
impl Options {
    /// The mode to request, before the umask, for a new file copied from `m`.
    fn file_mode(&self, m: &Metadata) -> u32 {
        if self.default_mode {
            0o666
        } else {
            m.mode() & 0o777
        }
    }
    /// The same for a new directory.
    fn directory_mode(&self, m: &Metadata) -> u32 {
        if self.default_mode {
            0o777
        } else {
            m.mode() & 0o1777
        }
    }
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
            preserve: Preserve {
                xattr: Xattr::Moving,
                ..Preserve::ALL
            },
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
type Entry = (Id, std::ffi::OsString);
fn entry(path: &Path) -> io::Result<Entry> {
    let name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    Ok((id(&fs::metadata(tree::parent(path))?), name.to_owned()))
}
fn id(m: &Metadata) -> Id {
    (m.dev(), m.ino())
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
fn open(src: &Path) -> io::Result<File> {
    File::open(src).map_err(|e| {
        let from = bu_quote::diagnostic(src);
        failed(e, || format!("cannot open {from} for reading"))
    })
}
fn directory_conflict(src: &Path, dst: &Path, source_directory: bool) -> io::Error {
    let (from, to) = if source_directory {
        ("directory", "non-directory")
    } else {
        ("non-directory", "directory")
    };
    said(
        if source_directory {
            io::ErrorKind::NotADirectory
        } else {
            io::ErrorKind::IsADirectory
        },
        format!(
            "cannot overwrite {to} {} with {from} {}",
            bu_quote::diagnostic(dst),
            bu_quote::diagnostic(src)
        ),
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
fn plain(path: &Path) -> String {
    bu_diag::input_name(path.as_os_str())
}
fn same_file(src: &Path, dst: &Path) -> io::Error {
    let quote = |p: &Path| bu_quote::diagnostic(p);
    said(
        io::ErrorKind::InvalidInput,
        format!("{} and {} are the same file", quote(src), quote(dst)),
    )
}
fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.to_owned())
}

pub struct Engine {
    options: Options,
    // Distinct names can share an inode or point to the same referent.
    destinations: HashSet<Entry>,
    // A later operand can name the same source inode. Check that the first
    // destination still names the inode we created before linking to it.
    links: HashMap<Id, (PathBuf, Id)>,
    /// The files that cp was given, each with the directory that has its name.
    sources: HashSet<(Id, Entry)>,
    /// The directories that cp was given, and where they went.
    trees: HashMap<Id, (PathBuf, Entry)>,
    /// Where a tree is prepared, and the name that messages show for it.
    stage: Option<(PathBuf, PathBuf)>,
    incomplete: Cell<bool>,
    /// A directory whose parent has a default ACL is created without it.
    umask: u32,
}
type Report = fn(&Path, &Path, Option<&Path>, Action);
type Prompt<'a> = dyn FnMut(&Path) -> io::Result<bool> + 'a;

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
            destinations: HashSet::new(),
            links: HashMap::new(),
            sources: HashSet::new(),
            trees: HashMap::new(),
            stage: None,
            incomplete: Cell::new(false),
            umask,
        }
    }

    /// Whether a copy so far lacks something that had to be preserved.
    pub fn incomplete(&self) -> bool {
        self.incomplete.get()
    }

    /// The name that messages show for a path that can be in the stage.
    fn name(&self, path: &Path) -> PathBuf {
        let name = self.stage.as_ref().and_then(|(stage, name)| {
            let rest = path.strip_prefix(stage).ok()?;
            Some(if rest.as_os_str().is_empty() {
                name.clone()
            } else {
                name.join(rest)
            })
        });
        name.unwrap_or_else(|| path.to_owned())
    }
    fn shown(&self, path: &Path) -> String {
        bu_quote::diagnostic(self.name(path))
    }

    /// The destination did not come to be.
    fn cannot_create(&self, src: &Path, dst: &Path, m: &Metadata, e: io::Error) -> io::Error {
        let kind = m.file_type();
        let (to, from) = (self.shown(dst), bu_quote::diagnostic(src));
        let node = self.options.recursive && !self.options.copy_contents;
        let what = match self.options.operation {
            Operation::Move => format!("move {from} to {to}"),
            _ if m.is_dir() => format!("create directory {to}"),
            Operation::HardLink => format!("create hard link {to} to {from}"),
            Operation::SymbolicLink => format!("create symbolic link {to} to {from}"),
            _ if m.is_symlink() => format!("create symbolic link {to}"),
            _ if node && kind.is_fifo() => format!("create fifo {to}"),
            _ if node && !m.is_file() => format!("create special file {to}"),
            _ => {
                if dst.as_os_str().as_encoded_bytes().ends_with(b"/") && message(&e).is_none() {
                    let text = format!("cannot create regular file {to}: Not a directory");
                    return said(io::ErrorKind::NotADirectory, text);
                }
                format!("create regular file {to}")
            }
        };
        failed(e, || format!("cannot {what}"))
    }

    /// Unlink what is in the way of a new file.
    fn unlink(&self, dst: &Path) -> io::Result<()> {
        fs::remove_file(dst).map_err(|e| failed(e, || format!("cannot remove {}", self.shown(dst))))
    }

    pub fn run(
        &mut self,
        src: &Path,
        dst: &Path,
        mut confirm: impl FnMut(&Path) -> io::Result<bool>,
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
                failed(e, || format!("failed to get attributes of {name}"))
            })?;
            if !meta.is_dir() {
                return Err(cannot("stat", src)(io::ErrorKind::NotADirectory.into()));
            }
            dirs.push((from, to, meta));
        }
        // Keep new parents accessible until their children are in place.
        // Apply source timestamps last, including on existing parents.
        let mut restore = Vec::new();
        let result = (|| {
            for (from, to, meta) in dirs.iter().rev() {
                let mode = if to.is_dir() {
                    None
                } else {
                    let bits = self.options.directory_mode(meta);
                    fs::DirBuilder::new()
                        .mode(if self.options.preserve.mode {
                            0o700
                        } else {
                            bits | 0o700
                        })
                        .create(to)
                        .map_err(cannot("make directory", to))?;
                    if let Some(report) = self.options.report {
                        report(from, to, None, Action::Parent)
                    }
                    Some(bits & !self.umask)
                };
                restore.push((from, to, meta, mode));
            }
            self.operand(src, dst, &mut confirm, false)
        })();
        for (from, to, meta, mode) in restore.into_iter().rev() {
            if let Some(bits) = mode.filter(|_| !self.options.preserve.mode) {
                fs::set_permissions(to, fs::Permissions::from_mode(bits))?;
            }
            self.attributes(from, to, meta)?;
        }
        result
    }

    /// Use when the caller already knows rename would cross devices.
    pub fn cross_device(
        &mut self,
        src: &Path,
        dst: &Path,
        mut confirm: impl FnMut(&Path) -> io::Result<bool>,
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
        .map_err(cannot("stat", src))?;
        if meta.is_dir() {
            if !self.options.recursive {
                return Err(io::ErrorKind::IsADirectory.into());
            }
            tree::check_destination(src, &meta, dst, moving)?;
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
        let named = meta.is_file() || meta.is_symlink();
        if copying && self.options.force && named && src == dst {
            // cp -bf of a file to itself makes its backup. The backup's name is
            // an ordinary destination, so a link there is written through.
            if let Some(path) = self.options.backup.name(dst)? {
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
                    false => e,
                };
                return Err(self.cannot_create(src, dst, &meta, e));
            }
        };
        self.replace(src, dst, &meta, confirm, cross, key)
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
                let text = format!("will not create hard link {to} to directory {from}");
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
            format!("failed to clone {to} from {from}")
        }))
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
        let old = lookup(dst).map_err(cannot("stat", dst))?;
        let validate_link = || -> io::Result<()> {
            if opts.operation == Operation::SymbolicLink
                && src.is_relative()
                && id(&fs::metadata(tree::parent(dst))?) != id(&fs::metadata(".")?)
            {
                let text = "can make relative symbolic links only in current directory";
                return Err(said(
                    io::ErrorKind::InvalidInput,
                    format!("{}: {text}", plain(dst)),
                ));
            }
            Ok(())
        };
        if old.is_none() {
            validate_link()?
        }
        let mut first = if opts.preserve.links {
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
        if let Some(target) = &old {
            if opts.overwrite == Overwrite::NoClobber {
                return Ok(Outcome::Skipped);
            }
            let refuse = || {
                let quote = |p: &Path| bu_quote::diagnostic(p);
                said(
                    io::ErrorKind::AlreadyExists,
                    format!(
                        "will not overwrite just-created {} with {}",
                        quote(dst),
                        quote(src)
                    ),
                )
            };
            // Check the entry before following a possibly dangling link, and
            // before prompting, backing up or staging a hard-linked payload.
            if !matches!(opts.backup, Backup::Numbered)
                && operand
                    .as_ref()
                    .is_some_and(|key| self.destinations.contains(key))
            {
                return Err(refuse());
            }
            let through = target.is_symlink()
                && !opts.remove_destination
                && matches!(opts.operation, Operation::Copy | Operation::AttributesOnly)
                && opts.opens(m)
                && first.is_none()
                && matches!(opts.backup, Backup::None);
            let resolved = if through {
                let name = || format!("not writing through dangling symlink {}", self.shown(dst));
                Some(fs::metadata(dst).map_err(|e| match e.kind() {
                    io::ErrorKind::NotFound => said(e.kind(), name()),
                    _ => cannot("stat", dst)(e),
                })?)
            } else {
                None
            };
            let dest = resolved.as_ref().unwrap_or(target);
            if let Operation::Install { mode, owner, group } = opts.operation {
                if opts.compare
                    && m.is_file()
                    && dest.is_file()
                    && m.len() == dest.len()
                    && mode == dest.mode() & 0o7777
                    && dest.uid() == owner.unwrap_or_else(|| bu_sys::user_ids().1)
                    && dest.gid() == group.unwrap_or_else(bu_sys::effective_gid)
                    && identical(src, dst, m.len()).unwrap_or(false)
                {
                    return Ok(Outcome::Skipped);
                }
            }
            if dest.is_dir() != m.is_dir() {
                return Err(directory_conflict(src, dst, m.is_dir()));
            }
            // Replacing the referent with its own link loses the payload.
            // A backup moves that payload aside before publication.
            if m.is_symlink()
                && matches!(opts.backup, Backup::None)
                && fs::metadata(src).is_ok_and(|referent| id(&referent) == id(target))
                // Another hard link only helps if the symlink uses that other entry.
                && !(moving && target.nlink() > 1 && entry(&fs::canonicalize(src)?)? != entry(dst)?)
            {
                if opts.operation == Operation::HardLink {
                    return Ok(Outcome::Skipped);
                }
                return Err(same_file(src, dst));
            }
            let source = fs::symlink_metadata(src)?;
            if opts.operation == Operation::HardLink && id(target) == id(m) {
                return Ok(Outcome::Skipped);
            }
            // Unlinking a distinct hard link leaves the source name intact.
            // Never apply this exception to a followed symlink or a path alias.
            let split_link = (opts.remove_destination
                || (moving && !matches!(opts.backup, Backup::None))
                || matches!(opts.operation, Operation::Install { .. }))
                && source.is_file()
                && source.nlink() > 1
                && id(&source) == id(target)
                && entry(src)? != entry(dst)?;
            if !split_link && (id(dest) == id(m) || id(target) == id(&source)) {
                return Err(same_file(src, dst));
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
            if opts.update
                && !m.is_dir()
                && first.is_none()
                && (m.mtime(), m.mtime_nsec()) <= (dest.mtime(), dest.mtime_nsec())
            {
                return Ok(Outcome::Skipped);
            }
            validate_link()?;
            let protected = moving
                && opts.overwrite == Overwrite::Replace
                && !opts.force
                && !target.is_symlink()
                && bu_sys::isatty_fd(0)
                && bu_sys::check_access(dst.as_os_str().as_encoded_bytes(), bu_sys::Access::WRITE)
                    .is_err();
            if (opts.overwrite == Overwrite::Interactive || protected) && !confirm(dst)? {
                return Ok(Outcome::Skipped);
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
            backup = opts.backup.name(dst)?;
            if let Some(path) = &backup {
                // The backup of last time does not come back after a failure, so
                // find an unreadable source now.
                let linking = matches!(
                    opts.operation,
                    Operation::HardLink | Operation::SymbolicLink
                );
                if !moving && !linking && m.is_file() && first.is_none() {
                    open(src)?;
                }
                if let Some(b) = lookup(path)? {
                    if self.destinations.contains(&entry(path)?)
                        || id(&b) == id(m)
                        || id(&b) == id(target)
                        || id(&b) == id(&fs::symlink_metadata(src)?)
                    {
                        return Err(invalid("backup would overwrite an operand"));
                    }
                }
                // A staged hard link must follow its first output through
                // the backup rename. The destination name will be vacant.
                if let Some(previous) = &first {
                    if entry(previous)? == entry(dst)? {
                        first = Some(path.clone());
                    }
                }
                fs::rename(dst, path).map_err(cannot("backup", dst))?;
            }
        }
        let result = if moving {
            self.move_file(src, dst, m, cross, first.as_deref())
        } else {
            let existing = old.as_ref().filter(|_| backup.is_none());
            self.leaf(src, dst, m, existing, first.as_deref())
                .map(|()| false)
        };
        let remove_source = result.or_else(|e| {
            if let Some(path) = &backup {
                fs::rename(path, dst)?
            }
            Err(e)
        })?;
        // Publication can succeed even if removing the source later fails.
        let out = fs::symlink_metadata(dst)?;
        if let Some(key) = operand {
            let is_stream =
                if out.is_symlink() && !m.is_symlink() && self.options.operation == Operation::Copy
                {
                    stream(&fs::metadata(dst)?)
                } else {
                    stream(&out)
                };
            if !is_stream || moving || self.options.recursive {
                self.destinations.insert(key);
            }
        }
        if remove_source {
            if m.is_dir() {
                fs::remove_dir_all(src)
            } else {
                fs::remove_file(src)
            }
            .map_err(cannot("remove", src))?
        }
        if self.options.preserve.links
            && !m.is_dir()
            && first.is_none()
            && (!out.is_symlink() || m.is_symlink())
        {
            self.links.insert(id(m), (dst.to_owned(), id(&out)));
        }
        if let Some(report) = self.options.report {
            report(
                src,
                dst,
                backup.as_deref(),
                if remove_source {
                    Action::CrossDevice
                } else if moving {
                    Action::Rename
                } else {
                    Action::Copy
                },
            );
            let copied = remove_source
                || matches!(
                    self.options.operation,
                    Operation::Copy | Operation::Install { .. }
                );
            if self.options.debug && copied && m.is_file() && first.is_none() {
                let zeros = self.holes(m);
                report(src, dst, None, Action::Method { zeros });
            }
            if remove_source {
                report(src, src, None, Action::Removed);
            }
        }
        Ok(Outcome::Done { backup })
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

    /// Unlink the old destination, and say so with -v.
    fn clear(&self, dst: &Path) -> io::Result<()> {
        self.unlink(dst)?;
        if let Some(report) = self.options.report.filter(|_| self.stage.is_none()) {
            report(dst, dst, None, Action::Removed);
        }
        Ok(())
    }

    fn leaf(
        &self,
        src: &Path,
        dst: &Path,
        m: &Metadata,
        existing: Option<&Metadata>,
        first: Option<&Path>,
    ) -> io::Result<()> {
        let exists = existing.is_some();
        let operation = self.options.operation;
        let refused = |e| self.cannot_create(src, dst, m, e);
        if matches!(operation, Operation::HardLink | Operation::SymbolicLink) {
            if exists {
                if !self.options.force
                    && !self.options.remove_destination
                    && self.options.overwrite != Overwrite::Interactive
                {
                    return Err(refused(io::ErrorKind::AlreadyExists.into()));
                }
                if self.options.remove_destination {
                    self.clear(dst)?
                } else {
                    self.unlink(dst)?
                }
            }
            return if operation == Operation::SymbolicLink {
                unix::symlink(src, dst)
            } else if !m.is_symlink() && src.is_symlink() {
                fs::hard_link(fs::canonicalize(src)?, dst)
            } else {
                fs::hard_link(src, dst)
            }
            .map_err(refused);
        }
        if operation == Operation::AttributesOnly && self.options.opens(m) {
            // The reference needs a source that it can read here too.
            open(src)?;
            if exists && self.options.remove_destination {
                self.clear(dst)?
            }
            if !exists || self.options.remove_destination {
                OpenOptions::new()
                    .create_new(true)
                    .write(true)
                    .mode(self.options.file_mode(m))
                    .open(dst)
                    .map_err(refused)?;
            }
            return self.attributes(src, dst, m);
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
                && existing.is_some_and(|target| target.is_file() && target.nlink() > 1))
            || first.is_some()
            || m.is_symlink()
            || matches!(self.options.operation, Operation::Install { .. });
        if let Some(path) = first {
            if exists {
                self.clear(dst)?
            }
            return fs::hard_link(path, dst).map_err(|e| {
                let (to, from) = (self.shown(dst), self.shown(path));
                failed(e, || format!("cannot create hard link {to} to {from}"))
            });
        }
        if m.is_symlink() {
            let link = fs::read_link(src).map_err(cannot("read symbolic link", src))?;
            if exists {
                self.clear(dst)?
            }
            unix::symlink(link, dst).map_err(refused)?;
        } else if self.options.recursive && !self.options.copy_contents && !m.is_file() {
            if exists {
                self.clear(dst)?;
            }
            let permissions = if self.options.preserve.mode {
                0o600
            } else {
                self.options.file_mode(m)
            };
            bu_sys::make_node(dst, (m.mode() & bu_sys::S_IFMT) | permissions, m.rdev())
                .map_err(refused)?;
        } else {
            if !m.is_file() && !stream(m) {
                return Err(io::ErrorKind::Unsupported.into());
            }
            let mut input = open(src)?;
            if exists && replace {
                self.clear(dst)?
            }
            let create = || {
                OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(
                        if self.options.preserve.mode
                            || matches!(operation, Operation::Install { .. })
                        {
                            0o600
                        } else {
                            self.options.file_mode(m)
                        },
                    )
                    .open(dst)
                    .map_err(refused)
            };
            let transfer = |input: &mut File, output: &mut File, holes| {
                transfer(input, output, holes).map_err(|(reading, e)| {
                    failed(e, || match reading {
                        true => format!("error reading {}", bu_quote::diagnostic(src)),
                        false => format!("error writing {}", self.shown(dst)),
                    })
                })
            };
            let mut output = if exists && !replace {
                match OpenOptions::new().write(true).open(dst) {
                    Ok(mut file) => {
                        let target = file.metadata()?;
                        if id(&target) == id(m) {
                            return Err(invalid("invalid destination"));
                        }
                        if stream(&target) {
                            return transfer(&mut input, &mut file, false);
                        }
                        if !target.is_file() {
                            return Err(invalid("invalid destination"));
                        }
                        file.set_len(0)?;
                        file
                    }
                    Err(_) if self.options.force => {
                        self.clear(dst)?;
                        create()?
                    }
                    Err(e) => return Err(refused(e)),
                }
            } else {
                create()?
            };
            transfer(&mut input, &mut output, self.holes(m))?;
        }
        self.attributes(src, dst, m)
    }

    /// The copy has its mode, but not the list. A move goes on, as the
    /// reference's does.
    fn without_acl(&self, src: &Path, dst: &Path, bits: u32, e: io::Error) {
        let to = bu_quote::locale(self.name(dst));
        let reason = bu_diag::file_error(&e);
        (self.options.warn)(&format!("preserving permissions for {to}: {reason}"));
        self.incomplete.set(true);
        let safe = bu_sys::acl::mode_without(src, bits);
        if safe != bits {
            let _ = fs::set_permissions(dst, fs::Permissions::from_mode(safe));
        }
    }

    fn attributes(&self, src: &Path, dst: &Path, m: &Metadata) -> io::Result<()> {
        let p = self.options.preserve;
        let (owner, group, mut mode) = match self.options.operation {
            Operation::Install { mode, owner, group } => (owner, group, Some(mode)),
            _ => (
                p.ownership.then(|| m.uid()),
                p.ownership.then(|| m.gid()),
                p.mode.then(|| m.mode() & 0o7777),
            ),
        };
        if owner.is_some() || group.is_some() {
            let change = if m.is_symlink() {
                unix::lchown(dst, owner, group)
            } else {
                unix::chown(dst, owner, group)
            };
            if let Err(e) = change {
                if matches!(self.options.operation, Operation::Install { .. }) {
                    return Err(io::Error::new(e.kind(), OwnershipError(e)));
                }
                // Only implicit preservation can tolerate unprivileged EPERM.
                if e.raw_os_error() != Some(bu_sys::errno::EPERM) || bu_sys::user_ids().1 == 0 {
                    let name = self.shown(dst);
                    return Err(failed(e, || {
                        format!("failed to preserve ownership for {name}")
                    }));
                }
                mode = mode.map(|bits| bits & !0o6000);
            }
        }
        // A new owner takes away file capabilities, which are an attribute,
        // and a mode without write permission refuses attributes.
        self.copy_xattrs(src, dst, m);
        let installing = matches!(self.options.operation, Operation::Install { .. });
        if installing {
            // Only what the requested mode gives, whatever the directory's
            // default list or an older file says.
            let _ = bu_sys::acl::remove(dst, false, true);
        }
        // Changing ownership can clear set-ID bits.
        if let Some(bits) = mode.filter(|_| !m.is_symlink()) {
            fs::set_permissions(dst, fs::Permissions::from_mode(bits)).map_err(|e| {
                let name = self.shown(dst);
                failed(e, || format!("setting permissions for {name}"))
            })?;
            if !installing {
                if let Err(e) = bu_sys::acl::copy(src, dst, m.is_dir()) {
                    self.without_acl(src, dst, bits, e);
                }
            }
        }
        if p.timestamps {
            bu_sys::set_file_times(
                dst,
                (m.atime(), m.atime_nsec()),
                (m.mtime(), m.mtime_nsec()),
                m.is_symlink(),
            )
            .map_err(|e| failed(e, || format!("preserving times for {}", self.shown(dst))))?;
        }
        Ok(())
    }
}

// Only seek over blocks that were read and are zero, so that holes are kept
// on every file system, and a hole that was full of data can become one. A seek
// beyond EOF does not extend a file, so explicitly size a trailing hole.
// An error says whether it came from reading.
fn transfer(input: &mut File, output: &mut File, holes: bool) -> Result<(), (bool, io::Error)> {
    let writing = |e| (false, e);
    let mut buffer = [0; 65536];
    let mut length = 0;
    loop {
        let count = match input.read(&mut buffer) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            result => result.map_err(|e| (true, e))?,
        };
        if count == 0 {
            break;
        }
        length += count as u64;
        let bytes = &buffer[..count];
        if !holes {
            output.write_all(bytes).map_err(writing)?;
            continue;
        }
        let mut start = 0;
        for (index, block) in bytes.chunks(4096).enumerate() {
            if block.iter().all(|b| *b == 0) {
                let end = index * 4096;
                output.write_all(&bytes[start..end]).map_err(writing)?;
                let skip = SeekFrom::Current(block.len() as i64);
                output.seek(skip).map_err(writing)?;
                start = end + block.len();
            }
        }
        output.write_all(&bytes[start..]).map_err(writing)?;
    }
    if holes {
        output.set_len(length).map_err(writing)?
    }
    Ok(())
}
