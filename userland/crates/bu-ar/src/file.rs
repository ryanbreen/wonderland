//! A new file in the place of an old one, and a file that the input names. ar, ranlib, strip,
//! objcopy, and elfedit replace their files here, and every object tool opens here what a
//! thin archive or a debugging link names.
use std::fs::{self, File, FileTimes, Metadata, OpenOptions, Permissions};
use std::io::{self, ErrorKind, Seek};
use std::os::unix::fs::{fchown, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

fn changed() -> io::Error {
    io::Error::other("the file changed while it was edited")
}
fn identity(file: &Metadata) -> (u64, u64) {
    (file.dev(), file.ino())
}
fn set_dates(file: &File, from: Option<&Metadata>) -> io::Result<()> {
    let Some(from) = from else {
        return Ok(());
    };
    let times = FileTimes::new().set_modified(from.modified()?);
    file.set_times(times.set_accessed(from.accessed()?))
}

/// Output that has a name of its own beside its destination until it is complete. Without a
/// `finish`, it goes away again.
pub struct Staged {
    /// Where the contents go.
    pub file: File,
    /// The name until then. A device or a pipe takes the contents directly, and has none.
    temp: PathBuf,
    dest: PathBuf,
    /// The file that is edited, open, and what it was.
    old: Option<(File, Metadata)>,
}

impl Staged {
    /// Output for `path`. `edited` is what the file there was when its contents were read, if
    /// they are what is edited: then the file keeps all but its contents. `mode` is for a new
    /// file, before the umask.
    pub fn new(path: &Path, edited: Option<&Metadata>, mode: u32) -> io::Result<Self> {
        if fs::metadata(path).is_ok_and(|m| !m.is_file() && !m.is_dir()) {
            return Ok(Self {
                file: OpenOptions::new().write(true).open(path)?,
                temp: PathBuf::new(),
                dest: PathBuf::new(),
                old: None,
            });
        }
        let dest = match path.is_symlink() {
            true => path.canonicalize()?,
            false => path.to_owned(),
        };
        let old = match edited {
            None => None,
            Some(meta) => {
                let file = match OpenOptions::new().write(true).open(&dest) {
                    // A program that runs can be replaced, but not written to.
                    Err(e) if e.kind() == ErrorKind::ExecutableFileBusy => File::open(&dest),
                    file => file,
                }?;
                if identity(&file.metadata()?) != identity(meta) {
                    return Err(changed());
                }
                Some((file, meta.clone()))
            }
        };
        // What replaces a file is private until it has the other's mode.
        let mode = if dest.exists() { 0o600 } else { mode };
        Self::beside(dest, old, mode)
    }

    /// Output for a file that takes the place of whatever `dest` is, even of a link.
    pub(crate) fn over(dest: &Path) -> io::Result<Self> {
        Self::beside(dest.to_owned(), None, 0o600)
    }

    fn beside(dest: PathBuf, old: Option<(File, Metadata)>, mode: u32) -> io::Result<Self> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        loop {
            let serial = NEXT.fetch_add(1, Ordering::Relaxed);
            let temp = dest.with_file_name(format!(".edit-{}-{serial}", std::process::id()));
            let file = OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .mode(mode)
                .open(&temp);
            match file {
                // Another run left it, or has it now.
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
                file => {
                    return Ok(Self {
                        file: file?,
                        temp,
                        dest,
                        old,
                    })
                }
            }
        }
    }

    /// Give the complete file its name. One that edits another has that one's mode, and a new
    /// one has `mode`, if there is one.
    pub fn finish(mut self, mode: Option<u32>, dates: Option<&Metadata>) -> io::Result<()> {
        if self.temp.as_os_str().is_empty() {
            return bu_sys::server::close_checked(self.file.try_clone()?);
        }
        let mut mode = mode;
        if let Some((old, meta)) = self.old.take() {
            // A rename would take one name from the file's others.
            if meta.nlink() > 1 || !self.takes_over(&old, &meta) {
                return self.overwrite(old, &meta, dates);
            }
            mode = Some(meta.mode() & 0o7777);
        }
        if let Some(mode) = mode {
            self.file.set_permissions(Permissions::from_mode(mode))?;
        }
        set_dates(&self.file, dates)?;
        // Some file systems tell of a failed write only here.
        bu_sys::server::close_checked(self.file.try_clone()?)?;
        fs::rename(&self.temp, &self.dest)?;
        self.temp.clear();
        Ok(())
    }

    /// Give the new file the owner and the attributes of the old one. The answer is false if
    /// it cannot have them.
    fn takes_over(&self, old: &File, meta: &Metadata) -> bool {
        let owners = |m: &Metadata| (m.uid(), m.gid());
        let Ok(own) = self.file.metadata() else {
            return false;
        };
        (owners(&own) == owners(meta)
            || fchown(&self.file, Some(meta.uid()), Some(meta.gid())).is_ok())
            && attributes(old, &self.file).is_ok()
    }

    /// Write the new contents over the old ones.
    fn overwrite(
        &mut self,
        mut old: File,
        meta: &Metadata,
        dates: Option<&Metadata>,
    ) -> io::Result<()> {
        self.file.rewind()?;
        let mut copy = || {
            let length = io::copy(&mut self.file, &mut old)?;
            old.set_len(length)?;
            // A write can take the bits of set-user-ID and set-group-ID, which only the owner
            // of the file can put back.
            let _ = old.set_permissions(Permissions::from_mode(meta.mode() & 0o7777));
            set_dates(&old, dates)?;
            bu_sys::server::close_checked(old.try_clone()?)
        };
        copy().map_err(|e| {
            // The old contents are gone, so the new ones stay.
            let temp = std::mem::take(&mut self.temp);
            let reason = bu_sys::errno::reason(&e);
            io::Error::new(
                e.kind(),
                format!("{reason}; the whole new file is {}", temp.display()),
            )
        })
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        if !self.temp.as_os_str().is_empty() {
            let _ = fs::remove_file(&self.temp);
        }
    }
}

/// Copy the extended attributes, of which access control lists are some.
fn attributes(from: &File, to: &File) -> io::Result<()> {
    use bu_sys::xattr;
    let mut names = match xattr::list(from, &mut []) {
        Err(e) if e.kind() == ErrorKind::Unsupported => return Ok(()),
        size => vec![0; size?],
    };
    let length = xattr::list(from, &mut names)?;
    for name in names[..length].split(|&b| b == 0).filter(|n| !n.is_empty()) {
        // A write takes the capabilities of a program away. The other one is the system's own.
        if matches!(name, b"security.capability" | b"com.apple.provenance") {
            continue;
        }
        let mut value = vec![0; xattr::get(from, name, &mut [])?];
        let length = xattr::get(from, name, &mut value)?;
        xattr::set(to, name, &value[..length])?;
    }
    Ok(())
}

/// Open a file that the input names. Only a regular file is opened: a device might never end,
/// and a pipe might wait for a writer that never comes.
pub fn named(path: &Path) -> io::Result<File> {
    let regular = |found: Metadata| match found.is_file() {
        true => Ok(()),
        false => Err(io::Error::new(
            ErrorKind::InvalidInput,
            "not a regular file",
        )),
    };
    regular(fs::metadata(path)?)?;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(bu_sys::OpenFlags::NONBLOCK as i32)
        .open(path)?;
    // Another file can have come to the name meanwhile.
    regular(file.metadata()?)?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// A file with two names, in a folder of its own.
    fn twin(test: &str) -> [PathBuf; 3] {
        let dir = std::env::temp_dir().join(format!("bu-ar-{test}-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let (one, two) = (dir.join("one"), dir.join("two"));
        fs::write(&one, "the old contents").unwrap();
        fs::hard_link(&one, &two).unwrap();
        [dir, one, two]
    }

    #[test]
    fn a_file_keeps_all_its_names() {
        let [dir, one, two] = twin("names");
        let meta = one.metadata().unwrap();
        let mut out = Staged::new(&one, Some(&meta), 0o666).unwrap();
        out.file.write_all(b"new").unwrap();
        out.finish(None, Some(&meta)).unwrap();
        let after = two.metadata().unwrap();
        let read = fs::read(&two).unwrap();
        let left = fs::read_dir(&dir).unwrap().count();
        fs::remove_dir_all(dir).unwrap();
        assert_eq!((&read[..], left), (&b"new"[..], 2));
        assert_eq!(identity(&after), identity(&meta));
        assert_eq!(after.modified().unwrap(), meta.modified().unwrap());
    }

    #[test]
    fn the_new_contents_stay_when_the_old_ones_are_lost() {
        let [dir, one, _] = twin("lost");
        let meta = one.metadata().unwrap();
        let mut out = Staged::new(&one, Some(&meta), 0o666).unwrap();
        out.file.write_all(b"new").unwrap();
        // A write to this one fails, as one to a full disk does.
        out.old = Some((File::open(&one).unwrap(), meta));
        let temp = out.temp.clone();
        let error = out.finish(None, None).unwrap_err().to_string();
        let read = fs::read(&temp).unwrap();
        fs::remove_dir_all(dir).unwrap();
        assert_eq!(read, b"new");
        assert!(error.contains(temp.to_str().unwrap()), "{error}");
    }
}
