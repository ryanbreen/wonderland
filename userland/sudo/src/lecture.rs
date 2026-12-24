//! The lecture that can come before the question for a password.
use super::*;
use bu_sudoers::Lecture;
use bu_sys::OpenFlags;
use std::{
    io::Read,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
};

const TEXT: &str = "
sudo runs a command with the rights of another user, and by default with those
of root. Such a command can read, change, and delete everything here.

    Think before you press Enter: nothing asks whether you are sure.
    Leave the files and the messages of other people alone.

The password that you type now does not show on the screen.

";
/// The longest text that a lecture file may hold.
const LONGEST: u64 = 64 * 1024;

/// Make sure that a directory is root's alone to change, and so is every
/// directory above it. What does not exist is made.
fn directory(path: &Path) -> Result<(), String> {
    let mut above = PathBuf::new();
    let parts = path.components().count();
    for (at, part) in path.components().enumerate() {
        above.push(part);
        let failed = |e: io::Error| format!("{}: {}", above.display(), bu_diag::file_error(&e));
        let mode = if at + 1 == parts { 0o700 } else { 0o711 };
        match fs::DirBuilder::new().mode(0o700).create(&above) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            made => made
                // Not of the caller's group, which sudo still has.
                .and_then(|()| std::os::unix::fs::lchown(&above, Some(0), Some(0)))
                .and_then(|()| fs::set_permissions(&above, fs::Permissions::from_mode(mode)))
                .map_err(failed)?,
        }
        let meta = fs::metadata(&above).map_err(failed)?;
        if !meta.is_dir() || meta.uid() != 0 || meta.mode() & 0o022 != 0 {
            return Err(format!(
                "{}: not a directory that only root can change",
                above.display()
            ));
        }
    }
    Ok(())
}

impl Call<'_> {
    fn lectured(&self) -> PathBuf {
        let directory = Path::new(OsStr::from_bytes(&self.defaults.lecture_status_dir));
        directory.join(self.caller.account.uid.to_string())
    }

    /// The lecture, if it is due.
    pub fn lecture(&self) -> Option<Vec<u8>> {
        match self.defaults.lecture {
            Lecture::Never => return None,
            Lecture::Once if fs::symlink_metadata(self.lectured()).is_ok() => return None,
            Lecture::Once | Lecture::Always => {}
        }
        let own = self.defaults.lecture_file.as_deref().and_then(|path| {
            let read = || -> io::Result<Vec<u8>> {
                let mut options = File::options();
                let flags = OpenFlags::NONBLOCK as i32;
                let file = options
                    .read(true)
                    .custom_flags(flags)
                    .open(OsStr::from_bytes(path))?;
                if !file.metadata()?.is_file() {
                    return Err(io::Error::other("not a regular file"));
                }
                let mut text = Vec::new();
                file.take(LONGEST).read_to_end(&mut text)?;
                Ok(text)
            };
            match read() {
                Ok(text) => Some(text),
                Err(e) if e.kind() == io::ErrorKind::NotFound => None,
                Err(e) => {
                    say(&[
                        b"lecture file ",
                        path,
                        b": ",
                        bu_diag::file_error(&e).as_bytes(),
                    ]);
                    None
                }
            }
        });
        Some(own.unwrap_or_else(|| TEXT.into()))
    }

    /// Note that this caller has had the lecture and gave the right password
    /// after it.
    pub fn learned(&self) {
        if self.defaults.lecture == Lecture::Never {
            return;
        }
        let path = self.lectured();
        let directory = directory(path.parent().unwrap_or(&path));
        let made = directory.and_then(|()| {
            let mut options = File::options();
            match options.write(true).create_new(true).mode(0o600).open(&path) {
                Err(e) if e.kind() != io::ErrorKind::AlreadyExists => {
                    Err(format!("{}: {}", path.display(), bu_diag::file_error(&e)))
                }
                _ => Ok(()),
            }
        });
        if let Err(why) = made {
            say(&[b"lecture not noted: ", why.as_bytes()]);
        }
    }
}
