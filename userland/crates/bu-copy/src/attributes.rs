//! Owner, permissions, extended attributes, and times of a finished copy.
//!
//! The sources are POSIX.1-2024 (cp and mv) and runs of Debian 13's programs as
//! black boxes, which take the steps in this order: times, owner, extended
//! attributes, and permissions. Until the last step, a copy that keeps the mode
//! or the owner is open to its owner alone, so nobody can use the permissions
//! of the one file with the group of the other. A copy with neither starts as
//! open as its source, less the umask.
use super::*;
use bu_acl::{Acl, GROUP, GROUP_OBJ, OTHER, UNDEFINED, USER};
use bu_sys::acl;
use bu_xattr::native;
use std::os::unix::ffi::OsStrExt;
use target::{Known, Target};

const SET_ID: u32 = 0o6000;
/// The permissions of the group and of others.
const SHARED: u32 = 0o077;

pub(super) fn unsupported(error: &io::Error) -> bool {
    // Std has no kind for ENOTSUP of macOS, which differs from EOPNOTSUPP.
    #[cfg(target_os = "macos")]
    if error.raw_os_error() == Some(bu_sys::errno::ENOTSUP) {
        return true;
    }
    error.kind() == io::ErrorKind::Unsupported
}

/// Whether a refusal to copy the attribute is the system keeping one of its
/// own, which does no harm to a move.
fn reserved(name: &[u8], error: &io::Error) -> bool {
    let own = if cfg!(target_os = "macos") {
        // Found by setting them as an ordinary user.
        name.starts_with(b"com.apple.system.")
            || matches!(name, b"com.apple.rootless" | b"com.apple.macl")
    } else {
        // The class of capabilities and security modules in xattr(7).
        !cfg!(target_os = "freebsd") && name.starts_with(b"security.")
    };
    own && error.kind() == io::ErrorKind::PermissionDenied
}

/// Whether an attribute stays behind on Linux whatever was asked. Found by
/// copying files with some sixty names with Debian's cp, whose xattr.conf(5)
/// was as installed. The lists of acl(5) go with the mode instead.
fn left_out(name: &[u8]) -> bool {
    let irix = |name: &[u8]| {
        matches!(
            name,
            b"ACL_FILE" | b"ACL_DEFAULT" | b"CAP_FILE" | b"MAC_FILE"
        )
    };
    cfg!(any(target_os = "linux", target_os = "breenix"))
        && (matches!(name, acl::ACCESS | acl::DEFAULT | b"security.evm")
            || name.starts_with(b"user.Beagle.")
            || name.starts_with(b"trusted.SGI_DMI_")
            || name.strip_prefix(b"trusted.SGI_").is_some_and(irix))
}

/// All that a call has to say, whatever its length. A short buffer is ERANGE,
/// 34 on every host, or one of the two errors that bu-sys gives on FreeBSD.
fn whole(read: impl Fn(&mut [u8]) -> io::Result<usize>) -> io::Result<Vec<u8>> {
    let short = |e: &io::Error| {
        let kinds = [io::ErrorKind::InvalidData, io::ErrorKind::WriteZero];
        e.raw_os_error() == Some(34) || kinds.contains(&e.kind())
    };
    let mut buffer = vec![0; 1 << 10];
    loop {
        match read(&mut buffer) {
            Ok(length) => {
                buffer.truncate(length);
                return Ok(buffer);
            }
            Err(e) if short(&e) && buffer.len() < 1 << 30 => buffer.resize(buffer.len() * 8, 0),
            Err(e) => return Err(e),
        }
    }
}

/// The list of a file, or the default list of a directory. A file system that
/// keeps no lists has none.
fn list(path: &Path, default: bool) -> io::Result<Option<Acl>> {
    decode(acl::get(path, default, true))
}
pub(super) fn decode(value: io::Result<Option<Vec<u8>>>) -> io::Result<Option<Acl>> {
    match value {
        Ok(Some(value)) => {
            let list = Acl::decode(&value).filter(|list| list.check().is_ok());
            list.ok_or(io::ErrorKind::InvalidData.into()).map(Some)
        }
        Err(e) if !unsupported(&e) => Err(e),
        _ => Ok(None),
    }
}

/// What the file's group gets, and what others get.
fn shared(list: &Acl) -> (u16, u16) {
    let entry = |tag| list.get(tag, UNDEFINED).map_or(0, |entry| entry.perm);
    (entry(GROUP_OBJ) & list.mask().unwrap_or(7), entry(OTHER))
}

/// The copy has another group than its source. That group was among the others
/// before, and the group of the source is among them now. Someone in the new
/// group can be in one that the list names too, and has the permissions of both
/// (acl(5)), so the new group gets no more than any of those.
fn part(list: &mut Acl) {
    let (group, other) = shared(list);
    let both = group & other;
    let mask = list.mask().unwrap_or(7);
    let named = list.0.iter().filter(|entry| entry.tag == GROUP);
    let least = named.fold(both, |least, entry| least & entry.perm & mask);
    list.put(GROUP_OBJ, UNDEFINED, least);
    list.put(OTHER, UNDEFINED, both);
}

/// The permissions of the group and of others where the list is lost. Those
/// whom it names are in the group or among the others then, and get no more
/// than it gave them.
fn without(list: &Acl) -> u32 {
    let (mut group, mut other) = shared(list);
    let mask = list.mask().unwrap_or(7);
    for entry in &list.0 {
        if entry.tag == USER {
            group &= entry.perm & mask;
        }
        if matches!(entry.tag, USER | GROUP) {
            other &= entry.perm & mask;
        }
    }
    u32::from(group << 3 | other)
}

/// Take away a list of macOS.
fn unlist(_to: &Target) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    _to.copy_extended(None)?;
    Ok(())
}

impl Engine {
    /// The mode to request, before the umask, for a copy of the file or the
    /// directory with `m`. Where a file has a list, the bits of its group are the
    /// list's mask, which is more than the group itself may have.
    pub(super) fn source_mode(&self, src: &Path, m: &Metadata) -> u32 {
        if self.options.default_mode {
            return if m.is_dir() { 0o777 } else { 0o666 };
        }
        let sticky = if m.is_dir() { m.mode() & 0o1000 } else { 0 };
        let mode = sticky | m.mode() & 0o777;
        if self.options.preserve.mode || m.is_symlink() || mode & 0o070 == 0 {
            return mode;
        }
        match self.source_list(src) {
            Ok(Some(list)) => mode & !SHARED | without(&list),
            _ => mode,
        }
    }

    /// The access control list of the source, of which the open file saves a search.
    fn source_list(&self, src: &Path) -> io::Result<Option<Acl>> {
        match &*self.input.borrow() {
            Some(file) => decode(acl::get_open(file, false)),
            None => list(src, false),
        }
    }

    /// The mode that open(2) or mkdir(2) gives a new file at PATH when asked for
    /// BITS: less the umask, or what the default list of the directory allows.
    pub(super) fn allowed(&self, path: &Path, bits: u32) -> u32 {
        match list(tree::parent(path), true) {
            Ok(Some(list)) => bits & (list.mode_bits() | !0o777),
            _ => bits & !self.umask,
        }
    }

    /// What a copy of the file with `m` has as soon as it is made. In a directory of this copy
    /// that has no default list, a file gets no list, and all get the same owner and group. If
    /// those are the source's, the permissions can be the source's from the start.
    pub(super) fn known(&self, src: &Path, m: &Metadata) -> Known {
        let keep = self.options.preserve;
        let Some(new) = self.new.as_ref().filter(|new| new.unlisted) else {
            return Known::default();
        };
        let mut known = Known {
            unlisted: true,
            ..Known::default()
        };
        if keep.xattr == Xattr::No {
            known.bare = keep.mode && matches!(self.source_list(src), Ok(None));
        } else {
            let input = self.input.borrow();
            let names = whole(|buffer| match &*input {
                Some(file) => bu_sys::xattr::list(file, buffer),
                None => native::list(src, m.is_symlink(), buffer),
            });
            known.names = names.ok();
            let names = known.names.as_ref();
            let is_list = |name: &[u8]| name == acl::ACCESS;
            known.bare = names.is_some_and(|names| !names.split(|&b| b == 0).any(is_list));
        }
        let Some(habit) = new.habit.get() else {
            return known;
        };
        known.owned = keep.ownership && habit.owner == (m.uid(), m.gid());
        let mode = m.mode() & 0o7777;
        // An attribute needs a file that its owner can write to.
        let writable = keep.xattr == Xattr::No || mode & 0o200 != 0;
        if keep.mode
            && known.owned
            && known.bare
            && habit.kept
            && writable
            && mode & (0o7000 | self.umask) == 0
        {
            known.mode = Some(mode);
        }
        known
    }

    /// Whether a new file stays closed to all but its owner until it is
    /// finished, because the permissions and the group belong together.
    pub(super) fn closed(&self) -> bool {
        let keep = self.options.preserve;
        keep.mode || keep.ownership || matches!(self.options.operation, Operation::Install { .. })
    }

    /// Close an old destination that gets the source's permissions, before
    /// anything of the source is in it. An owner other than us keeps the file
    /// as it is, and the copy fails when the permissions are due.
    pub(super) fn close(&self, to: &Target, old: &Metadata) {
        let bits = if old.is_dir() { 0o700 } else { 0o600 };
        if old.mode() & 0o7777 != bits {
            let _ = to.chmod(bits);
        }
        let _ = unlist(to);
    }

    /// Take from an old directory the permissions that its source does not
    /// give, before anything of the source is in it. One that is as open as
    /// its source stays so, because people can be using it. `close` says what
    /// happens to a directory of another owner.
    pub(super) fn narrow(&self, src: &Path, dst: &Path, m: &Metadata, id: Id) -> io::Result<()> {
        let keep = self.options.preserve;
        if !keep.mode {
            return Ok(());
        }
        let to = match Target::again(dst, id) {
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => return Ok(()),
            result => result.map_err(|e| self.unreached(dst, e))?,
        };
        let now = to.metadata().map_err(|e| self.unreached(dst, e))?;
        // Without the group's bits a list gives those whom it names nothing.
        let mut left = match (list(src, false), to.list(false)) {
            (Ok(theirs), Ok(ours)) if theirs == ours => m.mode() & SHARED,
            (Ok(Some(theirs)), Ok(None)) => without(&theirs),
            (Ok(Some(theirs)), Ok(Some(_))) => without(&theirs) & 0o007,
            (Ok(None), Ok(Some(_))) => m.mode() & 0o007,
            _ => 0,
        };
        if keep.ownership && now.gid() != m.gid() {
            let both = left >> 3 & left;
            left = both << 3 | both;
        }
        let unlike = {
            #[cfg(target_os = "macos")]
            let unlike = !to.same_extended(src).unwrap_or(false);
            #[cfg(not(target_os = "macos"))]
            let unlike = false;
            unlike
        };
        if unlike {
            left = 0;
        }
        let bits = now.mode() & 0o7777;
        if bits & SHARED & !left != 0 {
            let _ = to.chmod(bits & (left | !SHARED));
        }
        if unlike {
            let _ = unlist(&to);
        }
        Ok(())
    }

    /// The name leads to nothing that can get attributes.
    pub(super) fn unreached(&self, dst: &Path, e: io::Error) -> io::Error {
        failed(e, || failure::access(self.shown(dst)))
    }

    /// Whether a new file loses the list that it gets from its directory,
    /// because its own is to come. Nobody else reaches what is staged, and there
    /// a directory's refusal of attributes has to count.
    fn relists(&self) -> bool {
        let install = matches!(self.options.operation, Operation::Install { .. });
        self.stage.is_none() && (self.options.preserve.mode || install)
    }
    pub(super) fn unlisted(&self, to: &Target) {
        if self.relists() {
            let _ = unlist(to);
        }
    }

    /// Give a directory that was just made all of its owner's permissions, and
    /// no list of macOS while its own is to come. Return what it was made with,
    /// and a handle.
    pub(super) fn accessible(&self, path: &Path) -> io::Result<(Rc<Held>, Metadata)> {
        let owned = |made: &Metadata| made.mode() & 0o700 == 0o700;
        let mut closed = None;
        let dir = match self.at(path).open_directory() {
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                let to = Target::directory(self.at(path), path)?;
                let made = to.metadata()?;
                to.chmod(made.mode() & 0o7777 | 0o700)?;
                closed = Some(made);
                self.at(path).open_directory()?
            }
            dir => dir?,
        };
        let dir = Rc::new(Held::from(dir));
        let to = Target::made(path, dir.clone());
        self.unlisted(&to);
        let made = match closed {
            Some(made) => made,
            None => to.metadata()?,
        };
        if !owned(&made) {
            to.chmod(made.mode() & 0o7777 | 0o700)?;
        }
        Ok((dir, made))
    }

    /// Make the private directory for a move to `dst`. On macOS it gets a list
    /// from the directory above it, which can let others in whatever the mode
    /// is. What that list denies stays, because a refusal of attributes has to
    /// count there.
    pub(super) fn private(&self, stage: &Path) -> io::Result<()> {
        fs::DirBuilder::new().mode(0o700).create(stage)?;
        #[cfg(target_os = "macos")]
        if let Err(e) = Target::directory(self.at(stage), stage).and_then(|to| to.deny_extended()) {
            let _ = fs::remove_dir(stage);
            return Err(e);
        }
        Ok(())
    }

    fn warn(&self, error: &io::Error) {
        if let Some(warn) = self.options.warn {
            warn(message(error).unwrap_or(&Message::default()));
        }
    }

    /// Leave a copy that cannot be finished to its owner alone, and without
    /// the set-ID bits of an old destination.
    fn unfinished(&self, to: &Target, m: &Metadata, error: io::Error) -> io::Error {
        if !m.is_symlink() {
            let bits = match self.options.preserve.mode {
                true => m.mode() & 0o700,
                false => to.mode().unwrap_or(0) & !SET_ID,
            };
            if to.mode().is_ok_and(|now| now != bits) {
                let _ = to.chmod(bits);
            }
        }
        error
    }

    /// Whether `finish` changes nothing.
    pub(super) fn finished(&self, made: Option<u32>) -> bool {
        let keep = self.options.preserve;
        let install = matches!(self.options.operation, Operation::Install { .. });
        let kept = keep.mode || keep.ownership || keep.timestamps || keep.xattr != Xattr::No;
        !install && !kept && made.is_none()
    }

    /// Finish the directory that had the name `dst` and `id` before, or a new one
    /// that is still open.
    pub(super) fn leave(
        &self,
        src: &Path,
        dst: &Path,
        m: &Metadata,
        made: Option<u32>,
        id: Id,
        dir: Option<Rc<Held>>,
    ) -> io::Result<()> {
        if self.finished(made) {
            return Ok(());
        }
        let to = match dir {
            Some(dir) => Target::made(dst, dir),
            None => Target::again(dst, id).map_err(|e| self.unreached(dst, e))?,
        };
        self.finish(src, &to, m, made)
    }

    /// Finish a destination. `made` is the mode of a new one that does not get
    /// the source's.
    pub(super) fn finish(
        &self,
        src: &Path,
        to: &Target,
        m: &Metadata,
        made: Option<u32>,
    ) -> io::Result<()> {
        let keep = self.options.preserve;
        let install = matches!(self.options.operation, Operation::Install { .. });
        if keep.timestamps {
            let accessed = (m.atime(), m.atime_nsec());
            let modified = (m.mtime(), m.mtime_nsec());
            if let Err(e) = to.set_times(accessed, modified) {
                let e = failed(e, || {
                    tr!("preserving times for %s", self.shown(to.path))
                });
                if !install && self.stage.is_none() {
                    return Err(self.unfinished(to, m, e));
                }
                self.warn(&e);
            }
        }
        if let Operation::Install { mode, owner, group } = self.options.operation {
            if owner.is_some() || group.is_some() {
                to.chown(owner, group)
                    .map_err(|e| io::Error::new(e.kind(), OwnershipError(e)))?;
            }
            return self.permissions(src, to, m, mode, false);
        }
        let owned = match keep.ownership {
            true => self.owner(to, m)?,
            // The program of one user is no program of another.
            false => {
                !keep.mode
                    || m.mode() & SET_ID == 0
                    || m.is_dir()
                    || to
                        .metadata()
                        .is_ok_and(|now| (now.uid(), now.gid()) == (m.uid(), m.gid()))
            }
        };
        let copied = self.extended(src, to, m);
        if m.is_symlink() || self.stage.is_some() && copied.is_err() {
            return copied;
        }
        // POSIX clears the set-ID bits when the owner or the group is another.
        // The sticky bit means something on a directory alone, where the copy
        // would be open to more people without it.
        let limit = match (owned, m.is_dir()) {
            (true, _) => 0o7777,
            (false, true) => 0o1777,
            (false, false) => 0o777,
        };
        if keep.mode {
            let parted = !owned && keep.ownership;
            self.permissions(src, to, m, m.mode() & limit, parted)?;
        } else if keep.ownership || made.is_some() {
            let refused = |e| self.refused(to, e);
            let now = to.metadata().map_err(refused)?;
            let mut bits = made.unwrap_or(now.mode() & 0o7777) & limit;
            if !owned && made.is_some() && now.gid() != m.gid() {
                let mut list = Acl::from_mode(bits);
                part(&mut list);
                bits = bits & !SHARED | list.mode_bits() & SHARED;
            }
            if bits != now.mode() & 0o7777 {
                to.chmod(bits).map_err(refused)?;
            }
        }
        copied
    }

    /// Give a destination the owner and the group of its source, or say that
    /// it has another one now. Only root expects to be able to.
    fn owner(&self, to: &Target, m: &Metadata) -> io::Result<bool> {
        if to.known.owned {
            return Ok(true);
        }
        if self.options.preserve.mode && !m.is_symlink() && !to.made {
            let now = to.metadata().map_err(|e| self.refused(to, e))?;
            let moves = (now.uid(), now.gid()) != (m.uid(), m.gid());
            // An attribute needs write permission too.
            if moves && now.mode() & (SET_ID | SHARED) != 0 || now.mode() & 0o200 == 0 {
                self.close(to, &now);
            }
        }
        let Err(e) = to.chown(Some(m.uid()), Some(m.gid())) else {
            return Ok(true);
        };
        // A user can give a file to the other groups that they are in.
        let _ = to.chown(None, Some(m.gid()));
        let denied = [io::ErrorKind::PermissionDenied, io::ErrorKind::InvalidInput];
        if denied.contains(&e.kind()) && bu_sys::user_ids().1 != 0 {
            return Ok(false);
        }
        let name = self.shown(to.path);
        let e = failed(e, || tr!("failed to preserve ownership for %s", name));
        if self.stage.is_none() {
            return Err(self.unfinished(to, m, e));
        }
        self.warn(&e);
        Ok(false)
    }

    /// Copy the extended attributes. `Preserve::xattr` and the kind of copy say
    /// which failure counts, and the others do not stop the rest.
    fn extended(&self, src: &Path, target: &Target, m: &Metadata) -> io::Result<()> {
        let level = self.options.preserve.xattr;
        // FreeBSD reaches them through an open file, and a FIFO would block.
        let opens = m.is_file() || m.is_dir() || !cfg!(target_os = "freebsd");
        if level == Xattr::No || !opens {
            return Ok(());
        }
        let (moving, link) = (self.stage.is_some(), m.is_symlink());
        let mut errors: Vec<io::Error> = Vec::new();
        let mut problem = |name: &[u8], e: io::Error, what: &dyn Fn() -> Message| {
            let e = failed(e, what);
            if level == Xattr::Require || moving && !reserved(name, &e) {
                errors.push(e);
            } else if level == Xattr::Report {
                self.warn(&e);
            }
        };
        let from = || bu_quote::diagnostic(src);
        let to = || self.shown(target.path);
        let names = match &target.known.names {
            Some(names) => Ok(Cow::Borrowed(&names[..])),
            None => whole(|buffer| native::list(src, link, buffer)).map(Cow::Owned),
        };
        let names = match names {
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
                problem(b"", e, &|| tr!("listing attributes of %s", from()));
                Cow::Borrowed(&[][..])
            }
        };
        // Said once for all of them.
        let mut lost = None;
        let mut forked = false;
        for name in names.split(|&b| b == 0) {
            if name.is_empty() || left_out(name) {
                continue;
            }
            let shown = bu_quote::diagnostic(std::ffi::OsStr::from_bytes(name));
            let value = match whole(|buffer| native::get(src, link, name, buffer)) {
                Ok(value) => value,
                Err(e) => {
                    let what = || tr!("getting attribute %s of %s", shown, from());
                    problem(name, e, &what);
                    continue;
                }
            };
            match target.set_attribute(name, &value) {
                Ok(()) => forked |= cfg!(target_os = "macos") && name == b"com.apple.ResourceFork",
                Err(e) if unsupported(&e) => lost = Some(e),
                Err(e) => {
                    let what = || tr!("setting attribute %s for %s", shown, to());
                    problem(name, e, &what)
                }
            }
        }
        // A resource fork is contents for macOS, and writing it changes the times.
        if forked && self.options.preserve.timestamps {
            let accessed = (m.atime(), m.atime_nsec());
            let _ = target.set_times(accessed, (m.mtime(), m.mtime_nsec()));
        }
        if let Some(e) = lost {
            if moving {
                self.warn(&failed(e, || {
                    tr!("the extended attributes of %s are lost", to())
                }));
            } else if level == Xattr::Require {
                problem(b"", e, &|| tr!("setting attributes for %s", to()));
            }
        }
        let Some(first) = errors.first() else {
            return Ok(());
        };
        let mut text = Message::default();
        for one in errors.iter().filter_map(message) {
            text.next_line();
            text += one;
        }
        Err(said(first.kind(), text))
    }

    /// The permissions could not be changed.
    fn refused(&self, to: &Target, e: io::Error) -> io::Error {
        failed(e, || match self.options.operation {
            Operation::Install { .. } => {
                tr!("cannot change permissions of %s", self.shown(to.path))
            }
            _ => {
                tr!("preserving permissions for %s", bu_quote::marked(&*self.name(to.path)))
            }
        })
    }

    /// Give a destination the mode `bits` and the access control lists of its
    /// source, or none for install. `parted` is whether the owner or the group
    /// could not be given.
    fn permissions(
        &self,
        src: &Path,
        to: &Target,
        m: &Metadata,
        bits: u32,
        parted: bool,
    ) -> io::Result<()> {
        let result = self.lists(src, to, m, bits, parted);
        let (bits, lost) = result.map_err(|e| self.unfinished(to, m, self.refused(to, e)))?;
        let given = match to.known.mode == Some(bits) {
            true => Ok(()),
            false => to.chmod(bits),
        };
        let done = given.and(lost.map_or(Ok(()), Err));
        match done.map_err(|e| self.refused(to, e)) {
            Err(e) if self.stage.is_some() => self.warn(&e),
            result => return result,
        }
        Ok(())
    }

    /// Copy the lists, or take them away from a destination whose source has
    /// none. Return the mode that goes with them, and the error of a file system
    /// that keeps none. Nobody gets more than the source gives them in between.
    fn lists(
        &self,
        src: &Path,
        to: &Target,
        m: &Metadata,
        bits: u32,
        parted: bool,
    ) -> io::Result<(u32, Option<io::Error>)> {
        let install = matches!(self.options.operation, Operation::Install { .. });
        let mut lost = None;
        if m.is_dir() {
            if let Some(list) = list(src, true)? {
                match to.set_list(true, &list) {
                    Err(e) if unsupported(&e) => lost = Some(e),
                    result => result?,
                }
            } else if to.list(true)?.is_some() {
                to.remove_list(true)?;
            }
        }
        let kept = match install || to.known.bare {
            true => None,
            false => list(src, false)?,
        };
        let mut wanted = kept.unwrap_or_else(|| Acl::from_mode(bits));
        if parted && to.metadata()?.gid() != m.gid() {
            part(&mut wanted);
        }
        let mut open = wanted.mode_bits() & SHARED;
        let mut set = false;
        if !wanted.is_minimal() {
            match to.set_list(false, &wanted) {
                Err(e) if unsupported(&e) => {
                    open = without(&wanted);
                    lost = Some(e);
                }
                result => {
                    result?;
                    set = true;
                }
            }
        }
        if !set && !to.known.unlisted && to.list(false)?.is_some() {
            // The bits of the group are the list's mask until it goes, and the
            // group's own right after.
            let now = to.mode()?;
            if now & SHARED != 0 {
                to.chmod(now & !SHARED)?;
            }
            to.remove_list(false)?;
        }
        #[cfg(target_os = "macos")]
        if install {
            unlist(to)?;
        } else {
            match to.copy_extended(Some(src)) {
                // What the list denied cannot be told from the mode.
                Err(e) if unsupported(&e) => {
                    open = 0;
                    lost = Some(e);
                }
                result => result?,
            }
        }
        Ok((bits & !SHARED | open, lost))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Nobody gains from a lost group or a lost list: who was in the group is
    /// among the others then, and so is, or may be, whom the list names.
    #[test]
    fn a_loss_gives_nobody_more() {
        for (mode, parted) in [(0o640, 0), (0o664, 0o44), (0o604, 0), (0o775, 0o55)] {
            let mut list = Acl::from_mode(mode);
            part(&mut list);
            assert_eq!(list.mode_bits() & SHARED, parted, "{mode:o}");
        }
        // Someone in the new group can be in the one that the list refuses.
        let mut list = Acl::from_mode(0o644);
        list.put(GROUP, 1000, 0);
        list.put(bu_acl::MASK, UNDEFINED, 4);
        part(&mut list);
        assert_eq!(shared(&list), (0, 4));
        for (mode, tag, perm, mask, left) in [
            (0o640, USER, 7, 7, 0o40),
            (0o664, USER, 7, 4, 0o44),
            (0o644, USER, 0, 4, 0),
            (0o666, USER, 4, 6, 0o44),
            (0o664, GROUP, 0, 6, 0o60),
        ] {
            let mut list = Acl::from_mode(mode);
            list.put(tag, 1000, perm);
            list.put(bu_acl::MASK, UNDEFINED, mask);
            assert_eq!(without(&list), left, "{mode:o} {perm}");
        }
    }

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
