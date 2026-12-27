//! The file with the process ID of the server.
use crate::journal::fault;
use bu_sys::OpenFlags;
use std::{
    fs::{self, File, Metadata},
    io::{Read, Write},
    os::{
        fd::AsFd,
        unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    thread::sleep,
    time::Duration,
};

/// The file, for as long as the server runs. Another server can have taken the same file since,
/// and then it stays. Each holds the lock of the file while it looks at it and changes it.
pub struct PidFile(PathBuf);

fn said(error: std::io::Error) -> String {
    bu_diag::file_error(&error).to_string()
}
fn line() -> String {
    format!("{}\n", std::process::id())
}
/// Why the server does not write to this file. The folder can be one where others can put files,
/// and whoever owns the file chooses the process that a script ends.
fn refusal(about: &Metadata, own: u32) -> Option<&'static str> {
    let kind = about.file_type();
    if !kind.is_file() && !kind.is_char_device() {
        return Some("it is not a regular file");
    }
    if about.uid() != 0 && about.uid() != own {
        return Some("it belongs to another user");
    }
    (kind.is_file() && about.nlink() > 1).then_some("it is a hard link, and has another name too")
}
/// Open the file, and never what a link leads to. Nothing in it changes with that.
fn open(path: &Path, create: bool) -> Result<(File, Metadata), String> {
    let mut options = File::options();
    options.read(true).write(true).create(create).mode(0o644);
    options.custom_flags((OpenFlags::NOFOLLOW | OpenFlags::NONBLOCK) as i32);
    let file = options.open(path).map_err(|error| {
        match fs::symlink_metadata(path).is_ok_and(|about| about.is_symlink()) {
            true => "it is a symbolic link".into(),
            false => said(error),
        }
    })?;
    let about = file.metadata().map_err(said)?;
    match refusal(&about, bu_sys::user_ids().1) {
        Some(why) => Err(why.into()),
        None => Ok((file, about)),
    }
}
/// Take the lock of the file, which only a process that can write to it can have.
fn lock(file: &File) -> Result<(), String> {
    for _ in 0..50 {
        if bu_sys::accounts::try_lock_whole_file(file.as_fd()).map_err(said)? {
            return Ok(());
        }
        sleep(Duration::from_millis(20));
    }
    Err("another process has it locked".into())
}
/// Whether this is still the file of that name.
fn stands(path: &Path, about: &Metadata) -> bool {
    let place = |of: &Metadata| (of.dev(), of.ino());
    fs::symlink_metadata(path).is_ok_and(|now| place(&now) == place(about))
}
fn write(path: &Path) -> Result<(), String> {
    for _ in 0..10 {
        let (mut file, about) = open(path, true)?;
        // What is no file, such as /dev/null, is for others too.
        if about.is_file() {
            lock(&file)?;
            // The one that had the lock can have taken the file away.
            if !stands(path, &about) {
                continue;
            }
            // Others can have it open already, so another mode is not enough.
            if about.mode() & 0o022 != 0 {
                fs::remove_file(path).map_err(said)?;
                continue;
            }
            file.set_len(0).map_err(said)?;
        }
        return file.write_all(line().as_bytes()).map_err(said);
    }
    Err("other processes keep changing it".into())
}

impl PidFile {
    /// Write the file. Without it the server goes on, and the log says why.
    pub fn new(path: PathBuf) -> Option<Self> {
        if path.as_os_str() == "none" {
            return None;
        }
        match write(&path) {
            Ok(()) => Some(Self(path)),
            Err(why) => {
                fault!("Couldn't create pid file {path:?}: {why}");
                None
            }
        }
    }
}
impl Drop for PidFile {
    fn drop(&mut self) {
        let Ok((file, about)) = open(&self.0, false) else {
            return;
        };
        // Without the lock, another server can be about to write its own number.
        if !about.is_file() || lock(&file).is_err() || !stands(&self.0, &about) {
            return;
        }
        let mut text = Vec::new();
        // The file stays open until the end, and with it the lock.
        let read = (&file).take(32).read_to_end(&mut text);
        if read.is_ok() && text == line().as_bytes() {
            let _ = fs::remove_file(&self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};

    #[test]
    fn the_number_goes_only_into_a_file_of_the_server() {
        let folder = std::env::temp_dir().join(format!("sshd-pid-{}", std::process::id()));
        fs::create_dir(&folder).unwrap();
        let [path, other] = ["pid", "other"].map(|name| folder.join(name));
        let text = |path: &Path| fs::read_to_string(path).unwrap();
        fs::write(&other, "precious").unwrap();

        symlink(&other, &path).unwrap();
        assert_eq!(write(&path).unwrap_err(), "it is a symbolic link");
        fs::remove_file(&path).unwrap();
        fs::hard_link(&other, &path).unwrap();
        assert_eq!(
            write(&path).unwrap_err(),
            "it is a hard link, and has another name too"
        );
        assert_eq!(text(&other), "precious");
        fs::remove_file(&path).unwrap();
        // Another user's, as this one looks to a server of another account.
        let about = fs::metadata(&other).unwrap();
        let why = refusal(&about, about.uid() + 1);
        assert_eq!(why.is_none(), about.uid() == 0);
        fs::create_dir(&path).unwrap();
        assert!(PidFile::new(path.clone()).is_none());
        fs::remove_dir(&path).unwrap();

        // One that others could write to is made again.
        fs::write(&path, "a longer number\n").unwrap();
        fs::set_permissions(&path, PermissionsExt::from_mode(0o666)).unwrap();
        let mut old = File::options().write(true).open(&path).unwrap();
        let file = PidFile::new(path.clone()).unwrap();
        old.write_all(b"1\n").unwrap();
        assert_eq!(text(&path), line());
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o022, 0);
        drop(file);
        assert!(!path.exists());

        // The number of another server stays.
        let file = PidFile::new(path.clone()).unwrap();
        fs::write(&path, "1\n").unwrap();
        drop(file);
        assert_eq!(text(&path), "1\n");
        fs::remove_dir_all(&folder).unwrap();
    }
}
