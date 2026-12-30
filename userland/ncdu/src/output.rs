//! The file that an export goes to. A new file beside the old one takes its name when it is whole.
//! So an export can be written over the one that it is made from, and one that fails or is
//! canceled leaves what was there. A pipe, a device, and standard output are written straight.
use bu_sys::ScratchFile;
use std::{
    ffi::OsStr,
    fs::{self, File, Permissions},
    io,
    os::{
        fd::AsFd,
        unix::{
            ffi::OsStrExt,
            fs::{fchown, MetadataExt, PermissionsExt},
        },
    },
    path::{Path, PathBuf},
    time::SystemTime,
};

pub struct Output {
    pub file: File,
    /// The new file, and the name that it gets.
    beside: Option<(ScratchFile, PathBuf)>,
}

impl Output {
    pub fn open(path: &OsStr) -> io::Result<Self> {
        let straight = |file| Self { file, beside: None };
        if path == "-" {
            let out = io::stdout().as_fd().try_clone_to_owned()?;
            return Ok(straight(out.into()));
        }
        if path.as_bytes().ends_with(b"/") {
            return Err(io::ErrorKind::IsADirectory.into());
        }
        // One that nobody may write is not replaced either. Nothing in it changes here.
        let old = match File::options().write(true).open(path) {
            Ok(file) => Some((file.metadata()?, file)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        let place = place(path.into());
        if let Some((status, file)) = &old {
            if !status.is_file() || place.is_none() {
                if status.is_file() {
                    file.set_len(0)?;
                }
                return Ok(straight(file.try_clone()?));
            }
        }
        let place = place.ok_or(io::ErrorKind::NotFound)?;
        let time = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
        let time = time.unwrap_or_default().as_nanos();
        let new = place.with_file_name(format!(".ncdu-{:x}-{time:x}", std::process::id()));
        let Some((status, _)) = old else {
            let (scratch, file) = ScratchFile::create_with_mode(new, 0o666)?;
            return Ok(Self {
                file,
                beside: Some((scratch, place)),
            });
        };
        let (scratch, file) = ScratchFile::create(new)?;
        let made = file.metadata()?;
        if (made.uid(), made.gid()) != (status.uid(), status.gid()) {
            // Only root can give a file away. Else it is the user's from now on.
            let _ = fchown(&file, Some(status.uid()), Some(status.gid()));
        }
        file.set_permissions(Permissions::from_mode(status.mode() & 0o777))?;
        Ok(Self {
            file,
            beside: Some((scratch, place)),
        })
    }

    /// The device and the inode of the new file, which is not there for the scan.
    pub fn own(&self) -> Option<(u64, u64)> {
        self.beside.as_ref()?;
        let status = self.file.metadata().ok()?;
        Some((status.dev(), status.ino()))
    }

    /// It is whole.
    pub fn finish(self) -> io::Result<()> {
        let Some((scratch, place)) = self.beside else {
            return Ok(());
        };
        // Some disks say only now that they are full.
        self.file.sync_all()?;
        fs::rename(scratch.path(), place)?;
        scratch.keep()
    }
}

/// Where the file is, behind all links. None for a name that stands for a file that is open, as
/// /dev/stdout and /proc/self/fd/3 do.
fn place(mut path: PathBuf) -> Option<PathBuf> {
    // As many links as Linux follows.
    for _ in 0..40 {
        if path.starts_with("/proc") || path.starts_with("/dev/fd") {
            return None;
        }
        let Ok(target) = fs::read_link(&path) else {
            break;
        };
        path = path.parent().unwrap_or(Path::new("")).join(target);
    }
    Some(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Write, os::unix::fs::symlink};

    #[test]
    fn a_file_gets_its_name_when_it_is_whole() {
        let folder = std::env::temp_dir().join(format!("ncdu-output-{}", std::process::id()));
        fs::create_dir(&folder).unwrap();
        let (file, link) = (folder.join("file"), folder.join("link"));
        symlink("file", &link).unwrap();
        let write = |path: &Path, text: &str, is_whole: bool| {
            let output = Output::open(path.as_os_str()).unwrap();
            (&output.file).write_all(text.as_bytes()).unwrap();
            if is_whole {
                output.finish().unwrap();
            }
        };
        let names = || fs::read_dir(&folder).unwrap().count();
        // The link leads to nothing yet.
        write(&link, "one", false);
        assert_eq!(names(), 1);
        write(&link, "one", true);
        assert!(link.is_symlink() && fs::read(&file).unwrap() == b"one");
        fs::set_permissions(&file, Permissions::from_mode(0o640)).unwrap();
        write(&file, "two", false);
        assert_eq!((names(), fs::read(&file).unwrap()), (2, b"one".to_vec()));
        write(&file, "two", true);
        assert_eq!((names(), fs::read(&link).unwrap()), (2, b"two".to_vec()));
        assert_eq!(file.metadata().unwrap().mode() & 0o7777, 0o640);
        write(Path::new("/dev/null"), "three", true);
        fs::remove_dir_all(&folder).unwrap();
    }
}
