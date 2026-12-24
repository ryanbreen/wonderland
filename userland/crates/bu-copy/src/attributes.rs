//! Owner, permissions, extended attributes, and times of a finished copy.
use super::*;
use bu_acl::{Acl, GROUP_OBJ, UNDEFINED};
use bu_sys::acl;
use bu_xattr::native;

/// The names that xattr.conf(5) leaves out by default. The first four are
/// permissions, which are copied with the mode. An asterisk ends a prefix.
const SKIPPED: [&str; 16] = [
    "system.nfs4_acl",
    "system.nfs4acl",
    "system.posix_acl_access",
    "system.posix_acl_default",
    "trusted.SGI_ACL_DEFAULT",
    "trusted.SGI_ACL_FILE",
    "trusted.SGI_CAP_FILE",
    "trusted.SGI_DMI_*",
    "trusted.SGI_MAC_FILE",
    "xfsroot.*",
    "user.Beagle.*",
    "security.evm",
    "afs.*",
    // The security context, which --preserve=context names.
    "security.selinux",
    // macOS keeps this one itself.
    "com.apple.provenance",
    "com.apple.system.*",
];

fn skipped(name: &[u8]) -> bool {
    SKIPPED.iter().any(|skip| match skip.strip_suffix('*') {
        Some(prefix) => name.starts_with(prefix.as_bytes()),
        None => name == skip.as_bytes(),
    })
}

/// The file system or the system has no such thing.
fn unsupported(e: &io::Error) -> bool {
    let codes: &[i32] = if cfg!(any(target_os = "linux", target_os = "breenix")) {
        &[38, 95] // ENOSYS and EOPNOTSUPP, errno(3)
    } else {
        &[45, 102] // intro(2): ENOTSUP and, on macOS, EOPNOTSUPP
    };
    e.kind() == io::ErrorKind::Unsupported || e.raw_os_error().is_some_and(|n| codes.contains(&n))
}

/// Call `fill` with a larger buffer until the value fits.
fn whole(mut fill: impl FnMut(&mut [u8]) -> io::Result<usize>) -> io::Result<Vec<u8>> {
    const ERANGE: i32 = 34;
    let mut buffer = vec![0; 4096];
    loop {
        match fill(&mut buffer) {
            Ok(length) if length <= buffer.len() => {
                buffer.truncate(length);
                return Ok(buffer);
            }
            Err(e) if e.raw_os_error() != Some(ERANGE) || buffer.len() > 1 << 28 => return Err(e),
            _ => buffer.resize(buffer.len() * 4, 0),
        }
    }
}

/// An access or default ACL that says more than the mode does.
fn extended(path: &Path, default: bool) -> io::Result<Option<Acl>> {
    let value = match acl::get(path, default, true) {
        Err(e) if unsupported(&e) => None,
        Err(e) => {
            let name = bu_quote::diagnostic(path);
            return Err(failed(e, || format!("cannot get permissions of {name}")));
        }
        Ok(value) => value,
    };
    let acl = value.as_deref().and_then(Acl::decode);
    Ok(acl.filter(|acl| default || !acl.is_minimal()))
}

impl Engine {
    pub(super) fn attributes(&self, src: &Path, dst: &Path, m: &Metadata) -> io::Result<()> {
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
        // Changing the owner clears the capabilities among the attributes, so
        // these come after it. They come before a mode that forbids writing.
        let mut result = match p.xattr {
            Xattr::No => Ok(()),
            level => self.extended_attributes(src, dst, m, level),
        };
        // Changing ownership can clear set-ID bits.
        if let Some(bits) = mode.filter(|_| !m.is_symlink()) {
            let set = self.permissions(src, dst, m, bits);
            result = result.and(set);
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
        result
    }

    /// The mode, and the ACL (acl(5)) that goes with it. The group bits of a
    /// file that has an ACL are the ACL's mask, so where the ACL cannot go, the
    /// group gets only what the ACL allowed it. The reference gives it the mask.
    fn permissions(&self, src: &Path, dst: &Path, m: &Metadata, bits: u32) -> io::Result<()> {
        let name = || self.shown(dst);
        let install = matches!(self.options.operation, Operation::Install { .. });
        let mut acls = [None, None];
        if install {
            // What the directory's default ACL gave the new file goes away.
            match acl::remove(dst, false, true) {
                Err(e) if !unsupported(&e) => {
                    return Err(failed(e, || format!("setting permissions for {}", name())))
                }
                _ => (),
            }
        } else {
            acls[0] = extended(src, false)?;
            if m.is_dir() {
                acls[1] = extended(src, true)?;
            }
        }
        let mut bits = bits;
        let mut refused = None;
        for (default, acl) in [false, true].into_iter().zip(acls) {
            let Some(acl) = acl else { continue };
            if let Err(e) = acl::set(dst, default, true, &acl.encode()) {
                if !default {
                    let group = acl.get(GROUP_OBJ, UNDEFINED).map_or(0, |e| e.perm);
                    bits &= !0o070 | u32::from(group & 7) << 3;
                }
                refused.get_or_insert(e);
            }
        }
        let action = if install { "setting" } else { "preserving" };
        fs::set_permissions(dst, fs::Permissions::from_mode(bits))
            .map_err(|e| failed(e, || format!("{action} permissions for {}", name())))?;
        let Some(e) = refused else { return Ok(()) };
        let problem = failed(e, || format!("preserving permissions for {}", name()));
        // A move to a file system without ACLs goes on.
        if self.stage.is_some() {
            self.warn(&problem);
            return Ok(());
        }
        Err(problem)
    }

    fn warn(&self, problem: &io::Error) {
        if let Some(warn) = self.options.warn {
            warn(&problem.to_string());
        }
    }

    fn extended_attributes(
        &self,
        src: &Path,
        dst: &Path,
        m: &Metadata,
        level: Xattr,
    ) -> io::Result<()> {
        // FreeBSD reaches attributes through an open file, and opening a FIFO
        // or a device to read has effects of its own.
        if cfg!(target_os = "freebsd") && !m.is_file() && !m.is_dir() {
            return Ok(());
        }
        let link = m.is_symlink();
        let from = || bu_quote::diagnostic(src);
        let mut problems = Vec::new();
        let names = match whole(|buffer| native::list(src, link, buffer)) {
            Ok(names) => names,
            Err(e) if unsupported(&e) => return Ok(()),
            Err(e) => {
                problems.push(failed(e, || format!("listing attributes of {}", from())));
                Vec::new()
            }
        };
        let mut names = names
            .split(|&b| b == 0)
            .filter(|name| !name.is_empty() && !skipped(name))
            .peekable();
        // A user's attributes need a file that can be written.
        let mut restore = None;
        if names.peek().is_some() && !link {
            let old = fs::metadata(dst)?.permissions();
            if old.mode() & 0o200 == 0 {
                let open = fs::Permissions::from_mode(old.mode() & 0o7777 | 0o200);
                if fs::set_permissions(dst, open).is_ok() {
                    restore = Some(old);
                }
            }
        }
        for name in names {
            let key = || bu_quote::diagnostic(Path::new(&*String::from_utf8_lossy(name)));
            let value = match whole(|buffer| native::get(src, link, name, buffer)) {
                Ok(value) => value,
                Err(e) => {
                    let what = || format!("getting attribute {} of {}", key(), from());
                    problems.push(failed(e, what));
                    continue;
                }
            };
            match native::set(dst, link, name, &value) {
                Ok(()) => (),
                Err(e) if unsupported(&e) => {
                    if level == Xattr::Require {
                        let what = || format!("setting attributes for {}", self.shown(dst));
                        problems.push(failed(e, what));
                    }
                    break;
                }
                // The reference names the attribute twice, and not the file.
                Err(e) => problems.push(failed(e, || {
                    format!("setting attribute {0} for {0}", key())
                })),
            }
        }
        if let Some(old) = restore {
            fs::set_permissions(dst, old).map_err(|e| {
                failed(e, || format!("setting permissions for {}", self.shown(dst)))
            })?;
        }
        match level {
            Xattr::Require if !problems.is_empty() => {
                let lines: Vec<_> = problems.iter().map(io::Error::to_string).collect();
                Err(said(problems[0].kind(), lines.join("\n")))
            }
            Xattr::Report => {
                problems.iter().for_each(|problem| self.warn(problem));
                Ok(())
            }
            _ => Ok(()),
        }
    }
}
