//! One mount: what is asked of the kernel, and what is said when it refuses.
use crate::{
    image::{self, Image},
    options::{Options, BIND, MOVE, READ_ONLY, REC, REMOUNT},
    say,
};
use bu_diag::file_error;
use bu_probe::tags;
use std::{
    ffi::{OsStr, OsString},
    fs,
    io::{self, Write},
    os::unix::{ffi::OsStrExt, fs::DirBuilderExt},
    path::{Path, PathBuf},
};

/// The errors that mount(2) gives a meaning of its own, by the numbers that
/// Linux and Breenix share.
mod errno {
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
}

/// Breenix serves SMB shares through smbfsd, which mount runs as its helper.
#[cfg(target_os = "breenix")]
pub const SMB_HELPER: &str = "/sbin/smbfsd";

pub enum Failure {
    /// A helper that has already reported its own failure.
    #[cfg(target_os = "breenix")]
    Helper(u8),
    /// A status and what to say.
    Said(u8, Vec<u8>),
    Other(io::Error),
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
    pub prefix: Option<&'a OsStr>,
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

/// The filesystem type to use for a source that did not come with one.
fn detect(source: &OsStr, wanted: &OsStr, target: &OsStr) -> Result<OsString, Failure> {
    let refuse = |reason: &str| {
        let text = [target.as_bytes(), b": ", reason.as_bytes()].concat();
        Failure::Said(32, text)
    };
    if !Path::new(target).exists() {
        return Err(refused(target, "mount point does not exist."));
    }
    let shown = source.to_string_lossy();
    let mut file = fs::File::open(source).map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => refuse(&format!("special device {shown} does not exist.")),
        _ => refuse(&format!("cannot open {shown}: {}.", file_error(&e))),
    })?;
    let found = bu_probe::identify_as(&mut file, |s| {
        wanted.is_empty() || bu_mount::matches(wanted, OsStr::new(s.kind))
    });
    let mut found = found.unwrap_or_default().into_iter();
    found
        .find(|s| !s.partition)
        .map(|s| s.kind.into())
        .ok_or_else(|| {
            refuse(&format!(
                "cannot tell the filesystem type of {shown}, so name one with -t."
            ))
        })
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
        } else if flags & (BIND | MOVE) != 0 || Path::new(self.source).is_absolute() {
            resolve(self.source)
        } else {
            self.source.to_owned()
        };
        let image = if self.propagation_only || manner.fake && !manner.once {
            None
        } else {
            Image::of(&source, self.kind, &self.opts).map_err(|word| {
                let text = b": failed to parse mount options '";
                let text = [named.as_bytes(), text, word.as_bytes(), b"'."].concat();
                Failure::Said(1, text)
            })?
        };
        let device_kind = image.is_some() || image::has_device(self.kind);
        let mut source = if device_kind && !self.propagation_only {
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
        let target = resolve(&named);
        if manner.once
            && !self.propagation_only
            && already_mounted(&bu_mount::mounts()?, &source, &target, flags)
        {
            let text = [target.as_bytes(), b": filesystem already mounted."].concat();
            return Err(Failure::Said(32, text));
        }
        if !manner.fake {
            if !self.propagation_only {
                self.attach(&source, &target, manner, out)?;
            }
            for &flags in &self.opts.propagation {
                let none = OsStr::new("");
                bu_sys::disk::attach(OsStr::new("none"), &target, none, flags, none).map_err(
                    |e| match e.raw_os_error() {
                        Some(errno::EINVAL) => refused(&target, "not mount point or bad option."),
                        _ => explain(e, &source, &target, none, flags),
                    },
                )?;
            }
        }
        // The mount keeps a loop device from here on.
        drop(held);
        if manner.verbose {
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
            out.write_all(&[b"mount: ", &words.concat()[..]].concat())?;
        }
        Ok(())
    }

    fn attach(
        &self,
        source: &OsStr,
        target: &OsStr,
        manner: &Manner<'_>,
        out: &mut impl Write,
    ) -> Result<(), Failure> {
        let flags = self.opts.flags;
        let listed = self.kind.as_bytes().contains(&b',');
        let negated = self.kind.as_bytes().starts_with(b"no") && self.kind != "none";
        let kinds: Vec<OsString> = if flags & (BIND | MOVE | REMOUNT) != 0 {
            vec![self.kind.to_owned()]
        } else if negated {
            vec![detect(source, self.kind, target)?]
        } else if matches!(self.kind.as_bytes(), b"" | b"auto") {
            vec![detect(source, OsStr::new(""), target)?]
        } else if listed {
            let kinds = self.kind.as_bytes().split(|&b| b == b',');
            kinds.map(|k| OsStr::from_bytes(k).to_owned()).collect()
        } else {
            vec![self.kind.to_owned()]
        };
        #[cfg(target_os = "breenix")]
        if kinds[0] == "smb" && !manner.internal {
            if [source, target, self.opts.data.as_os_str()]
                .iter()
                .any(|s| s.to_str().is_none())
            {
                return Err(io::Error::other("invalid SMB configuration encoding").into());
            }
            return smb_helper(
                &[OsStr::new("--mount"), source, target, &self.opts.data],
                out,
            );
        }
        // Only Breenix has a helper to leave out.
        #[cfg(not(target_os = "breenix"))]
        let _ = (manner.internal, out);
        let mut last = Ok(());
        for kind in &kinds {
            last = self.attach_or_read(source, target, kind);
            if last.is_ok() {
                break;
            }
        }
        last
    }

    /// Mount the source, and read-only if it takes no writes and none were
    /// asked for with -w.
    fn attach_or_read(&self, source: &OsStr, target: &OsStr, kind: &OsStr) -> Result<(), Failure> {
        let flags = self.opts.flags;
        let failure = match self.attach_as(source, target, kind, flags) {
            Ok(()) => return Ok(()),
            Err(e) => e,
        };
        let protected = matches!(failure.raw_os_error(), Some(errno::EACCES | errno::EROFS));
        let busy = failure.raw_os_error() == Some(errno::EBUSY);
        let new = flags & (BIND | MOVE | REMOUNT | READ_ONLY) == 0;
        // A filesystem that is mounted read-only elsewhere is busy for another
        // that writes.
        if new && (protected || busy) && !self.opts.writable {
            let warning = b": WARNING: source write-protected, mounted read-only.";
            let read_only = flags | READ_ONLY;
            return self
                .attach_as(source, target, kind, read_only)
                .map(|()| say(&[target.as_bytes(), warning].concat()))
                .map_err(|e| explain(e, source, target, kind, read_only));
        }
        let source_name = source.to_string_lossy();
        Err(if new && protected {
            let text = "is write-protected but explicit read-write mode requested.";
            refused(target, &format!("{source_name} {text}"))
        } else if flags & (BIND | REMOUNT | READ_ONLY) == REMOUNT && protected {
            let text = format!("cannot remount {source_name} read-write, is write-protected.");
            refused(target, &text)
        } else {
            explain(failure, source, target, kind, flags)
        })
    }

    fn attach_as(
        &self,
        source: &OsStr,
        target: &OsStr,
        kind: &OsStr,
        flags: u64,
    ) -> io::Result<()> {
        let attach = |bits| bu_sys::disk::attach(source, target, kind, bits, &self.opts.data);
        if flags & BIND == 0 || flags & REMOUNT != 0 || flags & !(BIND | REC) == 0 {
            return attach(flags);
        }
        // The kernel ignores other flags on a new bind mount, so they take a
        // second call, which changes the top mount alone.
        attach(flags & (BIND | REC))?;
        let change = || {
            let existing = table()?.into_iter().rev().find(|m| m.target == target);
            attach(self.opts.over(&existing.unwrap_or_default().vfs) | REMOUNT)
        };
        change().inspect_err(|_| {
            // MNT_DETACH, since other mounts may have come along.
            let _ = bu_sys::unmount(target, if flags & REC != 0 { 2 } else { 0 });
        })
    }
}

/// What is mounted now, or nothing where that is not shown to this user: then
/// the kernel alone decides. A table that is there, and cannot be read whole,
/// must not count as empty.
fn table() -> io::Result<Vec<bu_mount::Mount>> {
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
    let reason = match code {
        errno::EPERM if bu_sys::user_ids().1 != 0 => "must be superuser to use mount.".into(),
        errno::EPERM => "permission denied.".into(),
        errno::ENOENT if !Path::new(target).exists() => "mount point does not exist.".into(),
        errno::ENOENT if !Path::new(source).exists() => {
            format!("special device {from} does not exist.")
        }
        errno::EINVAL if flags & REMOUNT != 0 => "mount point not mounted or bad option.".into(),
        errno::EINVAL | errno::ENOTDIR => format!(
            "wrong fs type, bad option, bad superblock on {from}, missing codepage or helper \
             program, or other error."
        ),
        errno::ENODEV => format!("unknown filesystem type '{}'.", kind.to_string_lossy()),
        errno::ENOTBLK => format!("{from} is not a block device."),
        errno::EBUSY => {
            let mounts = bu_mount::mounts().unwrap_or_default();
            match mounts.iter().find(|m| m.source == source) {
                Some(m) => format!("{from} already mounted on {}.", m.target.to_string_lossy()),
                None => format!("{from} already mounted or mount point busy."),
            }
        }
        errno::EIO => format!("can't read superblock on {from}."),
        errno::EROFS => format!("cannot mount {from} read-only."),
        _ => format!("mount(2) system call failed: {}.", file_error(&e)),
    };
    refused(target, &reason)
}
