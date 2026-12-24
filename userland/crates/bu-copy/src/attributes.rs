//! Owner, permissions, extended attributes, and times of a finished copy.
use super::*;
use bu_acl::{Acl, GROUP_OBJ, UNDEFINED};
use bu_sys::acl;
use bu_xattr::native;

/// The names that nobody misses. For Linux they are the ones that xattr.conf(5)
/// leaves out by default. The first four are permissions, which are copied with
/// the mode. An asterisk ends a prefix. Elsewhere the same names could be a
/// program's own.
const SKIPPED: &[&str] = if cfg!(any(target_os = "linux", target_os = "breenix")) {
    &[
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
    ]
} else if cfg!(target_os = "macos") {
    // macOS keeps these itself.
    &["com.apple.provenance", "com.apple.system.*"]
} else {
    &[]
};

/// The names that a system may keep for itself. Any other attribute belongs to
/// a user or a program. xattr(7) has the classes of Linux. macOS 27 refuses the
/// first two of its names, and uses the third to let applications read a file.
/// FreeBSD shows no attributes but those of users.
const RESERVED: &[&str] = if cfg!(any(target_os = "linux", target_os = "breenix")) {
    &["security.*", "system.*"]
} else if cfg!(target_os = "macos") {
    &[
        "com.apple.rootless",
        "com.apple.root.installed",
        "com.apple.macl",
    ]
} else {
    &[]
};

fn listed(list: &[&str], name: &[u8]) -> bool {
    list.iter().any(|item| match item.strip_suffix('*') {
        Some(prefix) => name.starts_with(prefix.as_bytes()),
        None => name == item.as_bytes(),
    })
}

/// Whether the system refused one of its own attributes, such as
/// security.capability for a user other than root.
fn reserved(name: &[u8], error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::PermissionDenied && listed(RESERVED, name)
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
        // A list of macOS can forbid all of the changes above, so it is last.
        #[cfg(target_os = "macos")]
        if mode.is_some()
            && !m.is_symlink()
            && !matches!(self.options.operation, Operation::Install { .. })
        {
            if let Err(e) = acl::copy_extended(src, dst) {
                result = result.and(self.without_list(e, dst));
            }
        }
        result
    }

    /// A move to a file system without ACLs, or with ones of another kind, says
    /// so and goes on. Any other error keeps the source, which has the only copy.
    fn without_list(&self, e: io::Error, dst: &Path) -> io::Result<()> {
        let kept = unsupported(&e) || e.kind() == io::ErrorKind::InvalidInput;
        let name = bu_quote::locale(self.name(dst));
        let problem = failed(e, || format!("preserving permissions for {name}"));
        if self.stage.is_some() && kept {
            self.warn(&problem);
            return Ok(());
        }
        Err(problem)
    }

    /// The mode, and the ACL (acl(5)) that goes with it. The group bits of a
    /// file that has an ACL are the ACL's mask, so where the ACL cannot go, the
    /// group gets only what the ACL allowed it. The reference gives it the mask.
    /// An ACL that the source lacks goes away too, whether the old destination
    /// or its directory gave it. The reference leaves it, and with it the access
    /// of those that it names.
    fn permissions(&self, src: &Path, dst: &Path, m: &Metadata, bits: u32) -> io::Result<()> {
        let name = || self.shown(dst);
        let install = matches!(self.options.operation, Operation::Install { .. });
        let action = if install { "setting" } else { "preserving" };
        let mut bits = bits;
        let mut refused = None;
        // Only a directory has a default ACL.
        for default in [false, true].into_iter().take(1 + usize::from(m.is_dir())) {
            // What a directory's default ACL gave an installed file goes away.
            let acl = match install {
                true => None,
                false => extended(src, default)?,
            };
            if let Some(acl) = acl {
                let Err(e) = acl::set(dst, default, true, &acl.encode()) else {
                    continue;
                };
                if !default {
                    let group = acl.get(GROUP_OBJ, UNDEFINED).map_or(0, |e| e.perm);
                    bits &= !0o070 | u32::from(group & 7) << 3;
                }
                refused.get_or_insert(e);
            }
            match acl::remove(dst, default, true) {
                Err(e) if !unsupported(&e) => {
                    return Err(failed(e, || format!("{action} permissions for {}", name())))
                }
                _ => (),
            }
        }
        fs::set_permissions(dst, fs::Permissions::from_mode(bits))
            .map_err(|e| failed(e, || format!("{action} permissions for {}", name())))?;
        refused.map_or(Ok(()), |e| self.without_list(e, dst))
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
        // The source of a move has the only copy, so it stays when an attribute
        // is lost. The reference removes it.
        let mut lost = false;
        let names = match whole(|buffer| native::list(src, link, buffer)) {
            Ok(names) => names,
            Err(e) if unsupported(&e) => return Ok(()),
            // listxattr(2) of macOS: a FIFO, a socket, or a device has none.
            Err(e)
                if cfg!(target_os = "macos")
                    && e.kind() == io::ErrorKind::PermissionDenied
                    && !(m.is_file() || m.is_dir() || link) =>
            {
                return Ok(())
            }
            Err(e) => {
                lost = true;
                problems.push(failed(e, || format!("listing attributes of {}", from())));
                Vec::new()
            }
        };
        let mut names = names
            .split(|&b| b == 0)
            .filter(|name| !name.is_empty() && !listed(SKIPPED, name))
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
        let mut none = false;
        for name in names {
            let key = || bu_quote::diagnostic(Path::new(&*String::from_utf8_lossy(name)));
            let value = match whole(|buffer| native::get(src, link, name, buffer)) {
                Ok(value) => value,
                Err(e) => {
                    let what = || format!("getting attribute {} of {}", key(), from());
                    lost |= !reserved(name, &e);
                    problems.push(failed(e, what));
                    continue;
                }
            };
            match native::set(dst, link, name, &value) {
                Ok(()) => (),
                // It may have no attributes, or none of this kind. A move says
                // so, for the source goes away; the reference says nothing.
                Err(e) if unsupported(&e) => {
                    let said = level == Xattr::Require || self.stage.is_some();
                    if said && !std::mem::replace(&mut none, true) {
                        let what = || format!("setting attributes for {}", self.shown(dst));
                        problems.push(failed(e, what));
                    }
                }
                Err(e) => {
                    lost |= !reserved(name, &e);
                    // The reference names the attribute twice, and not the file.
                    problems.push(failed(e, || {
                        format!("setting attribute {0} for {0}", key())
                    }));
                }
            }
        }
        if let Some(old) = restore {
            fs::set_permissions(dst, old).map_err(|e| {
                failed(e, || format!("setting permissions for {}", self.shown(dst)))
            })?;
        }
        let abandon = lost && self.stage.is_some();
        match level {
            _ if problems.is_empty() => Ok(()),
            _ if abandon || level == Xattr::Require => {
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A system refuses only its own attributes without harm to a move.
    #[test]
    fn a_refusal_is_harmless_for_reserved_names_only() {
        let denied = io::Error::from(io::ErrorKind::PermissionDenied);
        let full = io::Error::from(io::ErrorKind::StorageFull);
        let (own, others): (&[&str], &[&str]) = if cfg!(target_os = "macos") {
            (
                &["com.apple.rootless", "com.apple.macl"],
                &[
                    "com.example.note",
                    "com.apple.FinderInfo",
                    "com.apple.metadata:kMDItemComment",
                    "security.x",
                ],
            )
        } else if cfg!(target_os = "freebsd") {
            (&[], &["user.x"])
        } else {
            (
                &["security.capability"],
                &["user.x", "trusted.x", "com.apple.macl"],
            )
        };
        for name in own {
            assert!(reserved(name.as_bytes(), &denied), "{name}");
            assert!(!reserved(name.as_bytes(), &full), "{name}");
        }
        for name in others {
            assert!(!reserved(name.as_bytes(), &denied), "{name}");
        }
    }
}
