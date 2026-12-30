//! One mount: what is asked of the kernel, and what is said when it refuses.
use crate::{
    attach::{self, Job, Refusal},
    image::{self, Image, Look},
    options::{self, Options, BIND, MOVE, READ_ONLY, REMOUNT},
    safe, say,
};
use bu_diag::file_error;
use bu_mount::helper;
use bu_probe::tags;
use bu_sys::mounting::attribute;
use std::{
    ffi::{OsStr, OsString},
    fs,
    io::{self, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, PermissionsExt},
    },
    path::{Path, PathBuf},
};

/// The errors that mount(2) gives a meaning of its own, by the numbers that
/// Linux and Breenix share.
pub mod errno {
    pub const EPERM: i32 = 1;
    pub const ENOENT: i32 = 2;
    pub const EIO: i32 = 5;
    pub const EACCES: i32 = 13;
    pub const ENOTBLK: i32 = 15;
    pub const EBUSY: i32 = 16;
    pub const ENODEV: i32 = 19;
    pub const ENOTDIR: i32 = 20;
    pub const EINVAL: i32 = 22;
    pub const EROFS: i32 = 30;
    pub const ERANGE: i32 = 34;
}

/// Breenix serves SMB shares through smbfsd, which mount runs as its helper.
#[cfg(target_os = "breenix")]
pub const SMB_HELPER: &str = "/sbin/smbfsd";

pub enum Failure {
    /// A helper that has already reported its own failure.
    Helper(u8),
    /// A status and what to say.
    Said(u8, Vec<u8>),
    Other(io::Error),
    /// The source does not exist, and the options have nofail.
    Absent,
}
impl From<io::Error> for Failure {
    fn from(e: io::Error) -> Self {
        Self::Other(e)
    }
}

/// Run the SMB helper with these arguments after flushing our own output, so
/// that its lines follow ours. Its exit status becomes mount's.
#[cfg(target_os = "breenix")]
pub fn smb_helper(args: &[&OsStr], out: &mut impl Write) -> Result<(), Failure> {
    out.flush()?;
    let status = std::process::Command::new(SMB_HELPER).args(args).status()?;
    match status.code() {
        Some(0) => Ok(()),
        code => Err(Failure::Helper(
            code.and_then(|c| u8::try_from(c).ok()).unwrap_or(32),
        )),
    }
}

pub fn canonical(path: &OsStr) -> OsString {
    fs::canonicalize(path)
        .map(|p| p.into_os_string())
        .unwrap_or_else(|_| path.to_owned())
}

pub fn already_mounted(
    active: &[bu_mount::Mount],
    source: &OsStr,
    target: &OsStr,
    flags: u64,
) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Some(m) = active
        .iter()
        .rev()
        .find(|m| Path::new(&m.target) == Path::new(target))
    else {
        return false;
    };
    if flags & BIND != 0 {
        return match (fs::metadata(source), fs::metadata(target)) {
            (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
            _ => false,
        };
    }
    if m.source == source {
        return true;
    }
    let device = tags::device(source);
    let path = device.as_deref().unwrap_or(Path::new(source));
    path.is_absolute() && canonical(path.as_os_str()) == canonical(&m.source)
}

pub struct Request<'a> {
    pub source: &'a OsStr,
    pub target: &'a OsStr,
    pub kind: &'a OsStr,
    /// The user gave the type, also if that is an empty word.
    pub typed: bool,
    pub opts: Options,
    /// Only change how the target passes on mounts.
    pub propagation_only: bool,
}

/// What the command line asks of every mount.
pub struct Manner<'a> {
    pub fake: bool,
    pub literal: bool,
    pub once: bool,
    pub internal: bool,
    /// The source came from -L or -U.
    pub quoted: bool,
    /// Say what was done.
    pub verbose: bool,
    /// The same, with -a too.
    pub loud: bool,
    pub prefix: Option<&'a OsStr>,
    /// Leave options that nobody knows alone, which only a helper can do.
    pub sloppy: bool,
    /// The namespace that mount came from, if /proc shows it, and the name of the one that
    /// it is in.
    pub namespace: Option<(Option<fs::File>, &'a OsStr)>,
    pub no_table: bool,
}

impl Manner<'_> {
    pub fn target(&self, target: &OsStr) -> OsString {
        let Some(prefix) = self.prefix else {
            return target.to_owned();
        };
        let below = Path::new(target);
        let below = below.strip_prefix("/").unwrap_or(below);
        PathBuf::from(prefix).join(below).into_os_string()
    }
}

/// The filesystem types to try for a source that did not come with one: the one that it
/// holds, or else those that the kernel has for a device.
fn detect(
    source: &OsStr,
    wanted: &OsStr,
    kinds: Option<&OsStr>,
    target: &OsStr,
) -> Result<Vec<OsString>, Failure> {
    let fits = |kind: &OsStr| {
        (wanted.is_empty() || bu_mount::matches(wanted, kind))
            && kinds.is_none_or(|kinds| bu_mount::matches(kinds, kind))
    };
    if let Ok(mut file) = fs::File::open(source) {
        let found = bu_probe::identify_as(&mut file, |s| fits(OsStr::new(s.kind)));
        let mut found = found.unwrap_or_default().into_iter();
        if let Some(found) = found.find(|s| !s.partition) {
            return Ok(vec![found.kind.into()]);
        }
        // With another filesystem there, or with two that contradict each other, a type
        // that the kernel happens to take could do damage.
        let mut all = bu_probe::probe(&mut file).unwrap_or_default().into_iter();
        if all.any(|s| !s.partition && !s.damaged) {
            if kinds.is_some() {
                return Ok(Vec::new());
            }
            let shown = source.to_string_lossy();
            let text = format!("cannot tell the filesystem type of {shown}, so name one with -t.");
            return Err(Failure::Said(
                32,
                [target.as_bytes(), b": ", text.as_bytes()].concat(),
            ));
        }
    }
    let mut kinds = Vec::new();
    let mut add = |kind: &str| {
        let kind = OsString::from(kind);
        if fits(&kind) && !kinds.contains(&kind) {
            kinds.push(kind)
        }
    };
    let known = fs::read_to_string("/proc/filesystems").unwrap_or_default();
    let known = known.lines().filter_map(|line| line.strip_prefix('\t'));
    // filesystems(5): a list of its own, which a star continues with the kernel's.
    match fs::read_to_string("/etc/filesystems") {
        Ok(list) => {
            for word in list.lines().map(str::trim) {
                match word {
                    "*" => known.clone().for_each(&mut add),
                    "" => {}
                    word if word.starts_with('#') || word.starts_with("nodev") => {}
                    word => add(word),
                }
            }
        }
        Err(_) => known.for_each(add),
    }
    Ok(kinds)
}

/// The type of a network filesystem that a source without one names: HOST:DIR is on an NFS
/// server, and //HOST/SHARE on an SMB one. A name in /dev can have a colon too.
fn network(source: &OsStr) -> Option<&'static str> {
    let path = Path::new(source);
    if path.starts_with("/dev") || path.exists() {
        return None;
    }
    if source.as_bytes().contains(&b':') {
        return Some("nfs");
    }
    let share = path.components().nth(2).is_some();
    (share && source.as_bytes().starts_with(b"//")).then_some("cifs")
}

impl Request<'_> {
    /// Whether the source is a file whose filesystem is mounted on `target`.
    pub fn is_image_on(&self, target: &OsStr, active: &[bu_mount::Mount]) -> bool {
        Image::of(self.source, self.kind, &self.opts)
            .is_ok_and(|image| image.is_some_and(|image| image.is_on(target, active)))
    }

    pub fn perform(&self, manner: &Manner<'_>, out: &mut impl Write) -> Result<(), Failure> {
        let flags = self.opts.flags;
        if self.kind == "smb" && flags != 0 {
            return Err(io::Error::other("unsupported SMB mount flags").into());
        }
        if flags & MOVE != 0 && flags != MOVE {
            return Err(io::Error::other("incompatible move flags").into());
        }
        let resolve = |path: &OsStr| {
            if manner.literal {
                path.to_owned()
            } else {
                canonical(path)
            }
        };
        let named = manner.target(self.target);
        if let Some(Err(mode)) = &self.opts.mkdir {
            let mode = mode.to_string_lossy();
            let text = format!(": failed to parse mount options 'X-mount.mkdir={mode}'.");
            let text = [named.as_bytes(), text.as_bytes()].concat();
            return Err(Failure::Said(1, text));
        }
        let nonsense = |code: i32| {
            let text = self.opts.text();
            let mut text = [named.as_bytes(), UNPARSED, text.as_bytes(), b"'"].concat();
            if code != 0 {
                let reason = file_error(&io::Error::from_raw_os_error(code));
                text.extend([b": ", reason.as_bytes()].concat());
            }
            text.push(b'.');
            Failure::Said(1, text)
        };
        if let Some(code) = self.opts.nonsense() {
            return Err(nonsense(code));
        }
        let mapping = match &self.opts.mapping {
            Some(text) => Some(mapping(text).map_err(nonsense)?),
            None => None,
        };
        let source = if tags::split(self.source).is_some() {
            let unknown = || {
                let mut source = self.source.as_bytes().to_vec();
                if let Some((name, value)) = tags::split(self.source).filter(|_| manner.quoted) {
                    source = [name.as_bytes(), b"=\"", value, b"\""].concat();
                }
                let text = [named.as_bytes(), b": can't find ", &source, b"."].concat();
                Failure::Said(1, text)
            };
            tags::device(self.source)
                .ok_or_else(unknown)?
                .into_os_string()
        } else if self.opts.literal.0 {
            self.source.to_owned()
        } else if flags & (BIND | MOVE) != 0 || Path::new(self.source).is_absolute() {
            resolve(self.source)
        } else {
            self.source.to_owned()
        };
        let image = if self.propagation_only || manner.fake && !manner.once {
            None
        } else {
            Image::of(&source, self.kind, &self.opts).map_err(|word| {
                let text = [named.as_bytes(), UNPARSED, word.as_bytes(), b"'."].concat();
                Failure::Said(1, text)
            })?
        };
        let device_kind = image.is_some() || image::has_device(self.kind);
        let mut source = if device_kind && !self.propagation_only && !self.opts.literal.0 {
            resolve(&source)
        } else {
            source.clone()
        };
        let mut held = None;
        if let Some(image) = image {
            if image.is_on(&canonical(&named), &table()?) {
                let text = b": filesystem already mounted.";
                if manner.fake {
                    let target = canonical(&named);
                    return Err(Failure::Said(32, [target.as_bytes(), text].concat()));
                }
                let text = b" is already mounted.";
                let text = [named.as_bytes(), b": ", source.as_bytes(), text].concat();
                return Err(Failure::Said(1, text));
            }
            if !manner.fake {
                let makes = matches!(self.opts.mkdir, Some(Ok(_)));
                if Path::new(&source).exists() && !makes && !Path::new(&named).exists() {
                    return Err(refused(&named, "mount point does not exist."));
                }
                let device = image.set_up(&source, &named)?;
                source = device.device.clone().into_os_string();
                held = Some(device);
            }
        }
        if let (Some(Ok(mode)), false) = (&self.opts.mkdir, manner.fake) {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(*mode)
                .create(&named)
                .map_err(|e| {
                    let text = format!(": cannot create the directory: {}.", file_error(&e));
                    Failure::Said(32, [named.as_bytes(), text.as_bytes()].concat())
                })?;
        }
        let target = if self.opts.literal.1 {
            named.clone()
        } else {
            resolve(&named)
        };
        if manner.once
            && !self.propagation_only
            && already_mounted(&bu_mount::mounts()?, &source, &target, flags)
        {
            let text = [target.as_bytes(), b": filesystem already mounted."].concat();
            return Err(Failure::Said(32, text));
        }
        let mut helped = false;
        if !self.propagation_only {
            let protected = held.as_ref().is_some_and(|device| device.protected);
            helped = self.attach(&source, &target, mapping.as_ref(), protected, manner, out)?;
        }
        if !manner.fake {
            for &flags in &self.opts.propagation {
                let none = OsStr::new("");
                let Err(e) = bu_sys::disk::attach(OsStr::new("none"), &target, none, flags, none)
                else {
                    continue;
                };
                if helped {
                    let text = b": WARNING: failed to apply propagation flags.";
                    say(&[target.as_bytes(), text].concat());
                    continue;
                }
                return Err(match e.raw_os_error() {
                    Some(errno::EINVAL) => refused(&target, "not mount point or bad option."),
                    _ => explain(e, &source, &target, none, flags),
                });
            }
            self.own(&target)?;
        }
        // The mount keeps a loop device from here on.
        drop(held);
        if manner.verbose && !helped {
            let words: [&[u8]; 4] = if self.propagation_only {
                [
                    b"",
                    b"",
                    target.as_bytes(),
                    b" propagation flags changed.\n",
                ]
            } else {
                let action: &[u8] = match flags {
                    _ if flags & MOVE != 0 => b" moved to ",
                    _ if flags & BIND != 0 => b" bound on ",
                    _ => b" mounted on ",
                };
                [source.as_bytes(), action, target.as_bytes(), b".\n"]
            };
            let words = words.map(|word| match word.strip_suffix(b"\n") {
                Some(end) => [&safe(end)[..], b"\n"].concat(),
                None => safe(word),
            });
            out.write_all(&[b"mount: ", &words.concat()[..]].concat())?;
        }
        Ok(())
    }

    /// Change who the root of the mount belongs to, and its mode.
    fn own(&self, target: &OsStr) -> Result<(), Failure> {
        let id = |asked: &Option<Result<u32, i32>>| {
            asked.as_ref().and_then(|a| a.as_ref().ok().copied())
        };
        let (owner, group) = (id(&self.opts.owner), id(&self.opts.group));
        let failed = |what: &str, e: io::Error| {
            let text = format!(
                ": filesystem was mounted, but failed to change {what}: {}.",
                file_error(&e)
            );
            Failure::Said(2, [target.as_bytes(), text.as_bytes()].concat())
        };
        if owner.is_some() || group.is_some() {
            std::os::unix::fs::chown(target, owner, group).map_err(|e| failed("ownership", e))?;
        }
        if let Some(mode) = id(&self.opts.mode) {
            let mode = fs::Permissions::from_mode(mode);
            fs::set_permissions(target, mode).map_err(|e| failed("mode", e))?;
        }
        Ok(())
    }

    /// Mount, or have a helper do it, which gives true.
    fn attach(
        &self,
        source: &OsStr,
        target: &OsStr,
        mapping: Option<&fs::File>,
        protected: bool,
        manner: &Manner<'_>,
        out: &mut impl Write,
    ) -> Result<bool, Failure> {
        let flags = self.opts.flags;
        let listed = self.kind.as_bytes().contains(&b',');
        let negated = self.kind.as_bytes().starts_with(b"no") && self.kind != "none";
        let empty = self.kind.is_empty() && !self.typed;
        let guess = empty || self.kind == "auto" || negated;
        let other = flags & (BIND | MOVE | REMOUNT) != 0;
        let network = (guess && !negated && !other).then(|| network(source));
        let excused = || self.opts.nofail && !Path::new(source).exists();
        let kinds: Vec<OsString> = if let Some(Some(kind)) = network {
            vec![kind.into()]
        } else if other || manner.fake {
            vec![self.kind.to_owned()]
        } else if guess {
            if !Path::new(target).exists() {
                if excused() {
                    return Err(Failure::Absent);
                }
                return Err(refused(target, "mount point does not exist."));
            }
            let wanted = if negated { self.kind } else { OsStr::new("") };
            detect(source, wanted, self.opts.kinds.as_deref(), target)?
        } else if listed {
            let mut kinds = Vec::new();
            for kind in self.kind.as_bytes().split(|&b| b == b',').map(OsStr::from_bytes) {
                let found = match kind == "auto" {
                    // The others count, whatever it finds.
                    true => detect(source, OsStr::new(""), self.opts.kinds.as_deref(), target).unwrap_or_default(),
                    false => vec![kind.to_owned()],
                };
                for kind in found {
                    if !kinds.contains(&kind) {
                        kinds.push(kind);
                    }
                }
            }
            kinds
        } else {
            vec![self.kind.to_owned()]
        };
        #[cfg(target_os = "breenix")]
        if kinds.first().is_some_and(|kind| kind == "smb") && !manner.internal {
            if manner.fake {
                return Ok(false);
            }
            if self.part().is_some() || mapping.is_some() {
                let text = "X-mount.subdir and X-mount.idmap are not supported for smb";
                return Err(io::Error::other(text).into());
            }
            if [source, target, self.opts.data.as_os_str()]
                .iter()
                .any(|s| s.to_str().is_none())
            {
                return Err(io::Error::other("invalid SMB configuration encoding").into());
            }
            smb_helper(
                &[OsStr::new("--mount"), source, target, &self.opts.data],
                out,
            )?;
            return Ok(true);
        }
        let mut last = None;
        for kind in &kinds {
            let job = Job {
                source,
                target,
                kind,
                opts: &self.opts,
                mapping,
                protected,
                literal: (self.opts.literal.0, self.opts.literal.1 || manner.literal),
            };
            if !manner.internal && flags & (BIND | MOVE) == 0 {
                if let Some(program) = helper::find("mount", kind) {
                    return self.help(&program, &job, manner, out).map(|()| true);
                }
            }
            if manner.fake {
                return Ok(false);
            }
            let mut other_type = true;
            match self.attach_or_read(job, &mut other_type) {
                Ok(()) => return Ok(false),
                Err(e) => last = Some(e),
            }
            // Only another type of filesystem is worth another try.
            if guess && !other_type {
                break;
            }
        }
        Err(last.unwrap_or_else(|| {
            let text: &[u8] = b": no valid filesystem type specified.";
            Failure::Said(1, [target.as_bytes(), text].concat())
        }))
    }

    /// The directory of a new filesystem to show in place of its root.
    fn part(&self) -> Option<&OsStr> {
        let part = self.opts.part.as_ref()?.as_deref().ok()?;
        (self.opts.flags & REMOUNT == 0).then_some(part)
    }

    /// Run mount.TYPE, whose status becomes ours. It knows nothing of a mapping or of a part,
    /// so for these it runs apart, and what it mounted is attached here with them.
    fn help(
        &self,
        program: &helper::Helper,
        job: &Job<'_>,
        manner: &Manner<'_>,
        out: &mut impl Write,
    ) -> Result<(), Failure> {
        let (source, target, kind) = (job.source, job.target, job.kind);
        let apart = !manner.fake && (self.part().is_some() || job.mapping.is_some());
        if apart && (manner.namespace.is_some() || self.opts.flags & REMOUNT != 0) {
            let program = program.path.display();
            let text = format!(
                ": X-mount.subdir and X-mount.idmap cannot go with --namespace or a remount where \
                 {program} does the mount."
            );
            return Err(Failure::Said(
                32,
                [target.as_bytes(), text.as_bytes()].concat(),
            ));
        }
        let mut args = vec![source.to_owned(), target.to_owned()];
        for (given, flag) in [
            (manner.sloppy, "-s"),
            (manner.fake, "-f"),
            (manner.no_table, "-n"),
            (manner.loud, "-v"),
        ] {
            if given {
                args.push(flag.into());
            }
        }
        args.extend(["-o".into(), self.opts.for_helper()]);
        if let Some((_, name)) = &manner.namespace {
            args.extend(["-N".into(), helper::namespace(name)]);
        }
        if program.subtype {
            args.extend(["-t".into(), kind.to_owned()]);
        }
        out.flush()?;
        let mut tree = None;
        let status = if apart {
            let part = self.part().unwrap_or(OsStr::new("/"));
            let (status, found) = attach::apart(target, part, || program.run(&args, None))?;
            tree = Some(found);
            status
        } else {
            match &manner.namespace {
                None => program.run(&args, None),
                Some((Some(home), _)) => program.run(&args, Some(home)),
                // It must not run where a container chose what /sbin has.
                Some((None, _)) => Err(io::ErrorKind::NotFound.into()),
            }
        };
        match (status, tree) {
            (Ok(0), None) => Ok(()),
            (Ok(0), Some(Ok(tree))) => job.show(tree).map_err(|e| job.explain(e)),
            (Ok(0), Some(Err(error))) => match error.raw_os_error() {
                Some(_) => Err(job.explain(Refusal::of("open_tree() failed")(error))),
                None => {
                    let text = format!(": {error}.");
                    Err(Failure::Said(
                        32,
                        [target.as_bytes(), text.as_bytes()].concat(),
                    ))
                }
            },
            (Ok(status), _) => Err(Failure::Helper(status)),
            (Err(_), _) => {
                let text = b": failed to execute ";
                let program = program.path.as_os_str().as_bytes();
                Err(Failure::Said(
                    126,
                    [target.as_bytes(), text, program, b"."].concat(),
                ))
            }
        }
    }

    /// Mount the source, and read-only if it takes no writes and none were
    /// asked for with -w.
    fn attach_or_read(&self, mut job: Job<'_>, other_type: &mut bool) -> Result<(), Failure> {
        let (flags, source, target) = (self.opts.flags, job.source, job.target);
        let new = flags & (BIND | MOVE | REMOUNT) == 0 && !self.opts.read_only;
        // Breenix mounts what it cannot write, and makes it read-only. Linux refuses it.
        let alone = (self.opts.top.set | self.opts.tree.set) & attribute::READ_ONLY != 0;
        let look = (READS_ALONE && new && !alone && image::has_device(job.kind))
            .then(|| image::look(source, job.kind, None));
        if let (Some(Look::Reason(why)), true) = (&look, self.opts.writable) {
            *other_type = false;
            let source = source.to_string_lossy();
            return Err(refused(target, &format!("{source} {EXPLICIT}{why}")));
        }
        let failure = match job.run() {
            Ok(()) if look.is_some() => return self.tell(&job, &look.unwrap_or(Look::Fine)),
            Ok(()) => return Ok(()),
            Err(e) => e,
        };
        let code = failure.error.raw_os_error();
        *other_type = matches!(code, Some(errno::EINVAL | errno::ENODEV));
        let device = flags & BIND == 0 && image::has_device(job.kind);
        if self.opts.nofail
            && code == Some(errno::ENOENT)
            && !Path::new(source).exists()
            && (device || Path::new(target).exists())
        {
            return Err(Failure::Absent);
        }
        let protected = matches!(code, Some(errno::EACCES | errno::EROFS));
        let busy = code == Some(errno::EBUSY);
        // A filesystem that is mounted read-only elsewhere is busy for another
        // that writes.
        if new && (protected || busy) && !self.opts.writable {
            job.protected = true;
            return job
                .run()
                .map(|()| say(&[target.as_bytes(), WARNING].concat()))
                .map_err(|e| job.explain(e));
        }
        let source_name = source.to_string_lossy();
        Err(if new && protected {
            refused(target, &format!("{source_name} {EXPLICIT}"))
        } else if flags & (BIND | REMOUNT) == REMOUNT && !self.opts.read_only && protected {
            // It is the mount there that stays read-only, and fstab can have another source for it.
            let there = |m: &bu_mount::Mount| canonical(target) == m.target;
            let mounts = bu_mount::mounts().ok().filter(|_| READS_ALONE);
            let mount = mounts.and_then(|all| all.into_iter().rev().find(there));
            let (source, why) = match &mount {
                Some(m) => (m.source.to_string_lossy(), image::look(&m.source, &m.kind, m.device).lines()),
                None => (source_name, String::new()),
            };
            let text = format!("cannot remount {source} read-write, is write-protected.{why}");
            refused(target, &text)
        } else {
            job.explain(failure)
        })
    }

    /// Say that a new mount can only be read, and why, or take it back if -w was given.
    fn tell(&self, job: &Job<'_>, look: &Look) -> Result<(), Failure> {
        const RDONLY: i64 = 1;
        let target = job.target;
        let found = match bu_sys::statfs(Path::new(target)) {
            Ok(there) if there.f_flags & RDONLY == 0 => return Ok(()),
            Ok(_) => "can only be read, but explicit read-write mode requested.".into(),
            Err(_) if !self.opts.writable => return Ok(()),
            Err(e) => {
                let e = file_error(&e);
                format!("was mounted, but the system does not say whether it can be written: {e}.")
            }
        };
        let why = look.lines();
        if !self.opts.writable {
            let warning = match look {
                Look::Reason(_) => WARNING,
                _ => b": WARNING: mounted read-only.",
            };
            say(&[target.as_bytes(), warning, why.as_bytes()].concat());
            return Ok(());
        }
        let now = match bu_sys::unmount(target, 0) {
            Ok(()) => "It is not mounted any more.".into(),
            Err(e) => format!("It is still mounted: {}.", file_error(&e)),
        };
        let source = job.source.to_string_lossy();
        Err(refused(target, &format!("{source} {found}{why}\n       {now}")))
    }
}

const READS_ALONE: bool = cfg!(target_os = "breenix");
const WARNING: &[u8] = b": WARNING: source write-protected, mounted read-only.";
const EXPLICIT: &str = "is write-protected but explicit read-write mode requested.";

impl Job<'_> {
    /// What to say of a refusal: the kernel's words if it has some.
    fn explain(&self, refusal: Refusal) -> Failure {
        let flags = self.opts.flags | if self.protected { READ_ONLY } else { 0 };
        let shown = |line: &[u8]| String::from_utf8_lossy(&safe(line)).into_owned();
        let warnings: String = refusal
            .lines(b'w')
            .map(|l| format!("\n      * {}", shown(l)))
            .collect();
        let first = refusal.lines(b'e').next().map(shown);
        let failure = match first {
            Some(words) => refused(self.target, &format!("{}: {words}.", refusal.step)),
            None if refusal.step.contains("mount_setattr")
                || refusal.step.contains("open_tree") =>
            {
                let reason = file_error(&refusal.error);
                refused(self.target, &format!("{}: {reason}.", refusal.step))
            }
            None => explain(refusal.error, self.source, self.target, self.kind, flags),
        };
        match failure {
            Failure::Said(status, mut text) if !warnings.is_empty() => {
                text.extend(b"\nmount warning:");
                text.extend(warnings.as_bytes());
                Failure::Said(status, text)
            }
            failure => failure,
        }
    }
}

const UNPARSED: &[u8] = b": failed to parse mount options '";

/// The user namespace that X-mount.idmap names, or one with the mapping that it spells out.
fn mapping(text: &OsStr) -> Result<fs::File, i32> {
    let code = |e: io::Error| e.raw_os_error().unwrap_or(errno::EINVAL);
    if !text.as_bytes().starts_with(b"/") {
        let [users, groups] = options::maps(text.as_bytes())?;
        return bu_sys::mounting::user_namespace(&users, &groups).map_err(code);
    }
    let file = fs::File::open(text).map_err(code)?;
    match bu_sys::namespace::kind(&file).map_err(code)? {
        bu_sys::namespace::NEWUSER => Ok(file),
        _ => Err(errno::EINVAL),
    }
}

/// What is mounted now, or nothing where that is not shown to this user: then
/// the kernel alone decides. A table that is there, and cannot be read whole,
/// must not count as empty.
pub fn table() -> io::Result<Vec<bu_mount::Mount>> {
    match bu_mount::mounts() {
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
            ) =>
        {
            Ok(Vec::new())
        }
        all => all,
    }
}

pub fn refused(target: &OsStr, reason: &str) -> Failure {
    let hint = "\n       dmesg(1) may have more information after failed mount system call.";
    let text = [target.as_bytes(), b": ", reason.as_bytes(), hint.as_bytes()];
    Failure::Said(32, text.concat())
}

/// What a refusal means here (mount(2) ERRORS).
fn explain(e: io::Error, source: &OsStr, target: &OsStr, kind: &OsStr, flags: u64) -> Failure {
    let Some(code) = e.raw_os_error() else {
        return e.into();
    };
    let from = source.to_string_lossy();
    let below_shared = || {
        let table = bu_mount::mounts().unwrap_or_default();
        let moved = table.iter().rev().find(|m| m.target == source);
        let parent = moved.and_then(|m| table.iter().find(|p| p.id == m.parent));
        parent.is_some_and(|p| p.propagation.contains("shared"))
    };
    let reason = match code {
        errno::EPERM if bu_sys::user_ids().1 != 0 => "must be superuser to use mount.".into(),
        errno::EPERM => "permission denied.".into(),
        errno::ENOENT if !Path::new(target).exists() => "mount point does not exist.".into(),
        errno::ENOENT if !Path::new(source).exists() => {
            format!("special device {from} does not exist.")
        }
        errno::EINVAL if flags & REMOUNT != 0 => "mount point not mounted or bad option.".into(),
        errno::EINVAL if flags & MOVE != 0 && below_shared() => {
            "bad option; moving a mount residing under a shared mount is unsupported.".into()
        }
        errno::EINVAL | errno::ENOTDIR => format!(
            "wrong fs type, bad option, bad superblock on {from}, missing codepage or helper \
             program, or other error."
        ),
        errno::ENODEV => format!("unknown filesystem type '{}'.", kind.to_string_lossy()),
        errno::ENOTBLK => format!("{from} is not a block device."),
        errno::EBUSY => {
            let mounts = bu_mount::mounts().unwrap_or_default();
            match mounts.iter().find(|m| m.source == source) {
                Some(m) => {
                    let target = safe(m.target.as_bytes());
                    let target = String::from_utf8_lossy(&target);
                    format!("{from} already mounted on {target}.")
                }
                None => format!("{from} already mounted or mount point busy."),
            }
        }
        errno::EIO => format!("can't read superblock on {from}."),
        errno::EROFS => format!("cannot mount {from} read-only."),
        _ => format!("mount(2) system call failed: {}.", file_error(&e)),
    };
    refused(target, &reason)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_source_can_name_a_network_filesystem() {
        let kind = |source: &str| network(OsStr::new(source));
        for source in ["srv:/x", "[::1]:/", "a:b", "//srv/a:b"] {
            assert_eq!(kind(source), Some("nfs"), "{source}")
        }
        assert_eq!(kind("//no-such-server/share"), Some("cifs"));
        for source in ["//srv", "//srv/", "/srv/x", "none.img", "/dev/disk/by-path/a:0"] {
            assert_eq!(kind(source), None, "{source}")
        }
    }
}
