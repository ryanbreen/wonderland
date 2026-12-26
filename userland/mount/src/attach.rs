//! How the kernel is asked for a mount: through descriptors where it knows how, which
//! says why it refuses, and through mount(2) elsewhere.
use crate::options::{Change, Options, BIND, MOVE, READ_ONLY, REC, REMOUNT};
use bu_sys::mounting::{self, attribute, Context};
use std::{
    ffi::OsStr,
    fs::File,
    io,
    os::{
        fd::{AsFd, OwnedFd},
        unix::ffi::OsStrExt,
    },
};

/// A mount that the kernel did not make.
pub struct Refusal {
    pub error: io::Error,
    /// The call that failed, where it is worth a name.
    pub step: &'static str,
    /// The kernel's own words, each with e, w, or i before it.
    pub words: Vec<Vec<u8>>,
}
impl From<io::Error> for Refusal {
    fn from(error: io::Error) -> Self {
        Self {
            error,
            step: "",
            words: Vec::new(),
        }
    }
}
impl Refusal {
    pub fn of(step: &'static str) -> impl Fn(io::Error) -> Self {
        move |error| Self {
            error,
            step,
            words: Vec::new(),
        }
    }
    /// The lines of one kind.
    pub fn lines(&self, kind: u8) -> impl Iterator<Item = &[u8]> {
        let of_kind = move |line: &Vec<u8>| line.first() == Some(&kind);
        let lines = self.words.iter().filter(move |line| of_kind(line));
        lines.map(|line| line.get(2..).unwrap_or_default())
    }
}

/// What to mount, and where.
pub struct Job<'a> {
    pub source: &'a OsStr,
    pub target: &'a OsStr,
    pub kind: &'a OsStr,
    pub opts: &'a Options,
    /// The user namespace whose ID mapping the mount gets.
    pub mapping: Option<&'a File>,
    /// Mount the filesystem read-only, because it takes no writes.
    pub protected: bool,
    /// Whether a link that is the source or the target is meant itself.
    pub literal: (bool, bool),
}

/// The longest value that fsconfig(2) takes.
const LONGEST: usize = 255;
/// Every flag of a mount that a remount drops when no option asks for it. The kernel keeps
/// how access times work.
const DROPPED: u64 = attribute::READ_ONLY
    | attribute::NO_SUID
    | attribute::NO_DEVICES
    | attribute::NO_EXEC
    | attribute::NO_SYMLINKS;

impl Job<'_> {
    pub fn run(&self) -> Result<(), Refusal> {
        let flags = self.opts.flags;
        let long = |value: &OsStr| value.len() > LONGEST;
        let long = long(self.source)
            || self
                .opts
                .told
                .iter()
                .any(|(name, value)| long(name) || value.as_deref().is_some_and(long));
        let result = if flags & MOVE != 0 {
            return self.relocate();
        } else if long && flags & BIND == 0 {
            Err(unsupported())
        } else if flags & REMOUNT != 0 {
            self.change()
        } else {
            self.tree().and_then(|tree| self.show(tree))
        };
        match result {
            Err(e) if e.error.raw_os_error() == Some(ENOSYS) => self.classic(),
            result => result,
        }
    }

    /// Attach a tree that is ready, after what can only be done before anyone sees it.
    pub fn show(&self, tree: OwnedFd) -> Result<(), Refusal> {
        self.map(&tree)?;
        Ok(mounting::attach_tree(
            tree.as_fd(),
            self.target,
            !self.literal.1,
        )?)
    }

    fn map(&self, tree: &OwnedFd) -> Result<(), Refusal> {
        let Some(mapping) = self.mapping else {
            return Ok(());
        };
        let recursive = self.opts.flags & REC != 0;
        mounting::set_attributes(tree.as_fd(), recursive, 0, 0, Some(mapping.as_fd()))
            .map_err(Refusal::of("mount_setattr() failed: cannot set ID-mapping"))
    }

    /// A new mount, or a copy of one for a bind mount.
    fn tree(&self) -> Result<OwnedFd, Refusal> {
        let opts = self.opts;
        if opts.flags & BIND != 0 {
            let recursive = opts.flags & REC != 0;
            let tree = mounting::copy_tree(self.source, recursive, !self.literal.0)?;
            alter(&tree, opts.top, false)?;
            alter(&tree, opts.tree, true)?;
            return Ok(tree);
        }
        // What follows a dot is for the program behind fuse.
        let kind = self.kind.as_bytes();
        let (base, below) = match kind.iter().position(|&b| b == b'.') {
            Some(dot) if kind.starts_with(b"fuse") => (&kind[..dot], &kind[dot + 1..]),
            _ => (kind, &b""[..]),
        };
        let context = Context::new(self.kind).or_else(|e| match below {
            b"" => Err(e),
            _ => Context::new(OsStr::from_bytes(base)),
        })?;
        let told = |result: io::Result<()>| {
            result.map_err(|error| Refusal {
                error,
                step: "fsconfig() failed",
                words: context.messages(),
            })
        };
        if !below.is_empty() {
            told(context.set(OsStr::new("subtype"), Some(OsStr::from_bytes(below))))?;
        }
        told(context.set(OsStr::new("source"), Some(self.source)))?;
        if opts.read_only || self.protected {
            told(context.set(OsStr::new("ro"), None))?;
        }
        for (name, value) in &opts.told {
            told(context.set(name, value.as_deref()))?;
        }
        told(context.create())?;
        let tree = context.mount()?;
        let mut top = opts.top;
        if self.protected && opts.access {
            top.set |= attribute::READ_ONLY;
        }
        alter(&tree, top, false)?;
        alter(&tree, opts.tree, false)?;
        match &opts.part {
            Some(Ok(part)) => mounting::part_of_tree(tree.as_fd(), part)
                .map_err(Refusal::of("open_tree() failed")),
            _ => Ok(tree),
        }
    }

    /// Change a mount, and its filesystem unless this is for the mount alone.
    fn change(&self) -> Result<(), Refusal> {
        let opts = self.opts;
        // Only a mount that is attached nowhere takes a mapping, so a copy replaces it. What
        // cannot get one stays as it was.
        let copy = match self.mapping {
            Some(_) => {
                self.has_none_below()?;
                let copy = mounting::copy_tree(self.target, false, true)?;
                self.map(&copy)?;
                Some(copy)
            }
            None => None,
        };
        if opts.flags & BIND == 0 {
            let context = Context::of(self.target)?;
            let told = |result: io::Result<()>| {
                result.map_err(|error| Refusal {
                    error,
                    step: "fsconfig() failed",
                    words: context.messages(),
                })
            };
            if !opts.mount_alone {
                let access = if opts.read_only { "ro" } else { "rw" };
                told(context.set(OsStr::new(access), None))?;
            }
            for (name, value) in &opts.told {
                told(context.set(name, value.as_deref()))?;
            }
            told(context.reconfigure())?;
        }
        let mount = match &copy {
            Some(copy) => copy,
            None => &mounting::mounted_at(self.target)?,
        };
        let mut top = opts.top;
        if opts.flags & BIND == 0 && opts.tree == Change::default() {
            top.clear |= DROPPED;
            if opts.filesystem_alone {
                top.clear &= !attribute::READ_ONLY;
            }
        }
        alter(mount, top, false)?;
        alter(mount, opts.tree, true)?;
        if let Some(copy) = &copy {
            let old = mounting::copy_tree(self.target, false, true)?;
            // Once the mount is gone, a name such as "." leads nowhere from inside it.
            let target = crate::request::canonical(self.target);
            bu_sys::unmount(&target, DETACH)?;
            let put = |tree: &OwnedFd| mounting::attach_tree(tree.as_fd(), &target, true);
            put(copy).inspect_err(|_| {
                let _ = put(&old);
            })?;
        }
        Ok(())
    }

    /// Refuse a mount with others below it, which a copy would not have.
    fn has_none_below(&self) -> io::Result<()> {
        let table = bu_mount::mounts()?;
        let target = crate::request::canonical(self.target);
        let own = table.iter().rev().find(|m| m.target == target);
        let below = |own: &bu_mount::Mount| table.iter().any(|m| m.parent == own.id);
        if own.is_some_and(below) {
            let target = target.display();
            return Err(io::Error::other(format!(
                "{target}: a remount cannot set an ID-mapping while something is mounted below"
            )));
        }
        Ok(())
    }

    fn relocate(&self) -> Result<(), Refusal> {
        if self.mapping.is_some() {
            let refused = io::Error::from_raw_os_error(EPERM);
            let step = "mount_setattr() failed: cannot set ID-mapping";
            return Err(Refusal::of(step)(refused));
        }
        let none = OsStr::new("");
        Ok(bu_sys::disk::attach(
            self.source,
            self.target,
            none,
            MOVE,
            none,
        )?)
    }

    /// The same with mount(2).
    fn classic(&self) -> Result<(), Refusal> {
        let opts = self.opts;
        let needs_more = matches!(opts.part, Some(Ok(_)))
            || self.mapping.is_some()
            || opts.tree != Change::default()
            || opts.filesystem_alone
            || opts.mount_alone && opts.flags & BIND == 0;
        if needs_more {
            let text = "this kernel cannot mount with recursive, vfs, fs, X-mount.subdir, or \
                        X-mount.idmap";
            return Err(io::Error::new(io::ErrorKind::Unsupported, text).into());
        }
        let mut flags = opts.flags;
        if self.protected {
            flags |= READ_ONLY;
        }
        let attach =
            |bits| bu_sys::disk::attach(self.source, self.target, self.kind, bits, &opts.data);
        if flags & BIND == 0 || flags & REMOUNT != 0 || flags & !(BIND | REC) == 0 {
            return Ok(attach(flags)?);
        }
        // The kernel ignores other flags on a new bind mount, so they take a
        // second call, which changes the top mount alone.
        attach(flags & (BIND | REC))?;
        let change = || {
            let mut table = crate::request::table()?.into_iter().rev();
            let existing = table.find(|m| m.target == self.target);
            attach(opts.over(&existing.unwrap_or_default().vfs) | REMOUNT)
        };
        change().map_err(|e| {
            // Other mounts may have come along.
            let _ = bu_sys::unmount(self.target, if flags & REC != 0 { DETACH } else { 0 });
            e.into()
        })
    }
}

/// What a helper that ran apart gave: its status, and what it mounted at `target`, or `part`
/// of that.
pub type Helped = (io::Result<u8>, io::Result<OwnedFd>);

/// Run a helper where nobody sees what it mounts, so that nobody finds more there than
/// `part`, or finds it without its mapping.
pub fn apart(
    target: &OsStr,
    part: &OsStr,
    run: impl FnOnce() -> io::Result<u8> + Send,
) -> io::Result<Helped> {
    // The kernel lists whole paths, and --no-canonicalize leaves any name as it is.
    let target = crate::request::canonical(target);
    mounting::apart(|| {
        let mounts = || -> io::Result<usize> {
            let all = bu_mount::read(OsStr::new("/proc/thread-self/mountinfo"), true)?;
            Ok(all.iter().filter(|m| m.target == target).count())
        };
        let before = mounts()?;
        let status = run();
        let find = || {
            if mounts()? <= before {
                return Err(io::Error::other("the helper mounted nothing"));
            }
            mounting::part_below(mounting::mounted_at(&target)?.as_fd(), part)
        };
        let tree = match status {
            Ok(0) => find(),
            _ => Err(io::ErrorKind::Other.into()),
        };
        Ok((status, tree))
    })
}

/// MNT_DETACH.
const DETACH: u32 = 2;
const EPERM: i32 = 1;
const ENOSYS: i32 = if cfg!(any(target_os = "macos", target_os = "freebsd")) {
    78
} else {
    38
};

/// The answer of a kernel that lacks the newer calls.
fn unsupported() -> Refusal {
    io::Error::from_raw_os_error(ENOSYS).into()
}

fn alter(tree: &OwnedFd, change: Change, recursive: bool) -> io::Result<()> {
    if change == Change::default() {
        return Ok(());
    }
    mounting::set_attributes(tree.as_fd(), recursive, change.set, change.clear, None)
}
