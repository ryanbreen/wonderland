//! The file, directory, or node that gets the attributes of a copy.
//!
//! Whoever owns the directory above it can put something else under its name at
//! any time, such as a link to a file of root's. So the calls go through a
//! handle on what was made or opened, and never look the name up again.
use super::*;
use attributes::decode;
use bu_acl::Acl;
use bu_sys::acl::{self, Held};

pub(super) struct Target<'a> {
    /// The name that it had, for messages.
    pub path: &'a Path,
    /// A symbolic link has none, and neither has a device that does not open
    /// on a system whose handles have to. The calls take the name of such a
    /// thing, and follow no link there.
    held: Option<Held>,
}

fn replaced() -> io::Error {
    io::Error::other("Another file has taken its name during the copy")
}

/// Look up a name once. Only Linux has handles on what the user cannot read,
/// so elsewhere the owner gets that permission for a moment.
fn hold(path: &Path, follow: bool, directory: bool) -> io::Result<Held> {
    let entry = bu_sys::Entry {
        parent: None,
        name: path,
    };
    let open = || Held::open(&entry, follow, directory);
    let denied = match open() {
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied && bu_sys::user_ids().1 != 0 => e,
        result => return result,
    };
    let mode = fs::metadata(path)?.mode() & 0o7777;
    if fs::set_permissions(path, fs::Permissions::from_mode(mode | 0o400)).is_err() {
        return Err(denied);
    }
    let held = open()?;
    held.set_mode(mode)?;
    Ok(held)
}

impl<'a> Target<'a> {
    pub fn new(path: &'a Path, held: Held) -> Self {
        let held = Some(held);
        Self { path, held }
    }

    pub fn link(path: &'a Path) -> Self {
        Self { path, held: None }
    }

    /// A file that was there before. A link to it is followed.
    pub fn existing(path: &'a Path) -> io::Result<Self> {
        Ok(Self::new(path, hold(path, true, false)?))
    }

    /// A directory that was just made.
    pub fn directory(path: &'a Path) -> io::Result<Self> {
        Ok(Self::new(path, hold(path, false, true)?))
    }

    /// The directory that had this name and `id` before.
    pub fn again(path: &'a Path, id: Id) -> io::Result<Self> {
        let held = hold(path, true, true)?;
        match super::id(&held.metadata()?) == id {
            true => Ok(Self::new(path, held)),
            false => Err(replaced()),
        }
    }

    /// A node like the one with `m` that was just made.
    pub fn node(path: &'a Path, m: &Metadata) -> io::Result<Self> {
        let like = |now: &Metadata| {
            now.file_type() == m.file_type() && (m.file_type().is_fifo() || now.rdev() == m.rdev())
        };
        let (held, now) = match hold(path, false, false) {
            Ok(held) => {
                let now = held.metadata()?;
                (Some(held), now)
            }
            Err(e) => (None, fs::symlink_metadata(path).map_err(|_| e)?),
        };
        match like(&now) {
            true => Ok(Self { path, held }),
            false => Err(replaced()),
        }
    }

    /// The file, for its data.
    pub fn file(&self) -> io::Result<&File> {
        let held = self.held.as_ref().ok_or(io::ErrorKind::Unsupported)?;
        Ok(held.file())
    }

    pub fn metadata(&self) -> io::Result<Metadata> {
        match &self.held {
            Some(held) => held.metadata(),
            None => fs::symlink_metadata(self.path),
        }
    }

    pub fn mode(&self) -> io::Result<u32> {
        Ok(self.metadata()?.mode() & 0o7777)
    }

    pub fn chmod(&self, bits: u32) -> io::Result<()> {
        match &self.held {
            Some(held) => held.set_mode(bits),
            None if self.metadata()?.is_symlink() => Err(replaced()),
            None => fs::set_permissions(self.path, fs::Permissions::from_mode(bits)),
        }
    }

    pub fn chown(&self, user: Option<u32>, group: Option<u32>) -> io::Result<()> {
        match &self.held {
            Some(held) => held.chown(user, group),
            None => unix::lchown(self.path, user, group),
        }
    }

    pub fn set_times(&self, accessed: (i64, i64), modified: (i64, i64)) -> io::Result<()> {
        match &self.held {
            Some(held) => held.set_times(accessed, modified),
            None => bu_sys::set_file_times(self.path, accessed, modified, true),
        }
    }

    pub fn set_attribute(&self, name: &[u8], value: &[u8]) -> io::Result<()> {
        match &self.held {
            Some(held) => held.set_attribute(name, value),
            None => bu_xattr::native::set(self.path, true, name, value),
        }
    }

    /// The list, or the default list of a directory.
    pub fn list(&self, default: bool) -> io::Result<Option<Acl>> {
        decode(match &self.held {
            Some(held) => held.get(default),
            None => acl::get(self.path, default, false),
        })
    }

    pub fn set_list(&self, default: bool, list: &Acl) -> io::Result<()> {
        match &self.held {
            Some(held) => held.set(default, &list.encode()),
            None => acl::set(self.path, default, false, &list.encode()),
        }
    }

    pub fn remove_list(&self, default: bool) -> io::Result<()> {
        match &self.held {
            Some(held) => held.remove(default),
            None => acl::remove(self.path, default, false),
        }
    }
}

/// The list of macOS, which a new file gets from its directory, and which can
/// let others in whatever the mode is.
#[cfg(target_os = "macos")]
impl Target<'_> {
    pub fn copy_extended(&self, from: Option<&Path>) -> io::Result<()> {
        let held = self.held.as_ref().ok_or(io::ErrorKind::Unsupported)?;
        held.copy_extended(from)
    }

    pub fn same_extended(&self, other: &Path) -> io::Result<bool> {
        let held = self.held.as_ref().ok_or(io::ErrorKind::Unsupported)?;
        held.same_extended(other)
    }

    pub fn deny_extended(&self) -> io::Result<()> {
        let held = self.held.as_ref().ok_or(io::ErrorKind::Unsupported)?;
        held.deny_extended()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A name can lead to another file between the look at a source and its
    /// opening.
    #[test]
    fn a_source_that_was_replaced_is_not_copied() {
        let dir = std::env::temp_dir().join(format!("bu-copy-source-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let [source, other, dest] = ["source", "other", "dest"].map(|n| dir.join(n));
        fs::write(&source, "text").unwrap();
        fs::write(&other, "secret").unwrap();
        let seen = fs::symlink_metadata(&source).unwrap();
        fs::remove_file(&source).unwrap();
        unix::symlink(&other, &source).unwrap();
        let engine = Engine::new(Options::recursive());
        let error = engine.leaf(&source, &dest, &seen, None, None).unwrap_err();
        assert!(error.to_string().contains("was replaced"), "{error}");
        assert!(!dest.exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    /// The directory for a move to another file system lets in nobody that the
    /// one above it does, but still refuses what that one does.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_private_directory_allows_nobody() {
        let dir = std::env::temp_dir().join(format!("bu-copy-stage-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        for rule in [
            "everyone allow list,search,read,readattr,file_inherit,directory_inherit",
            "staff allow read,file_inherit",
            "everyone deny writeextattr,file_inherit,directory_inherit",
        ] {
            let mut chmod = std::process::Command::new("/bin/chmod");
            let status = chmod.args(["+a", rule]).arg(&dir).status();
            assert!(status.unwrap().success());
        }
        let stage = dir.join("stage");
        let engine = Engine::new(Options::moving());
        engine.private(&stage).unwrap();
        let payload = stage.join("payload");
        fs::write(&payload, "secret").unwrap();
        for path in [&stage, &payload] {
            let list = std::process::Command::new("/bin/ls")
                .arg("-lde")
                .arg(path)
                .output();
            let list = String::from_utf8(list.unwrap().stdout).unwrap();
            assert!(!list.contains(" allow "), "{list}");
            assert_eq!(list.matches(" deny writeextattr").count(), 1, "{list}");
        }
        // With nothing to deny, no list is left.
        let mut chmod = std::process::Command::new("/bin/chmod");
        assert!(chmod
            .args(["-a#", "0"])
            .arg(&dir)
            .status()
            .unwrap()
            .success());
        let stage = dir.join("open");
        engine.private(&stage).unwrap();
        fs::write(stage.join("payload"), "secret").unwrap();
        for path in [stage.join("payload"), stage] {
            let list = Held::from(File::open(&path).unwrap());
            assert!(list.same_extended(Path::new("/dev/null")).unwrap());
        }
        fs::remove_dir_all(&dir).unwrap();
    }
}
