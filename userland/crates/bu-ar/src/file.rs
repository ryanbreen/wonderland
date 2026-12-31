//! A new file in the place of an old one, and a file that the input names. ar, ranlib, strip,
//! objcopy, and elfedit replace their files here, and every object tool opens here what a
//! thin archive or a debugging link names.
use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

/// Have a file or a directory on the disk. Not every file system can do that.
pub(crate) fn sync(file: &File) -> io::Result<()> {
    match file.sync_all() {
        Err(e) if matches!(e.kind(), ErrorKind::InvalidInput | ErrorKind::Unsupported) => Ok(()),
        done => done,
    }
}

/// Give a finished file, whose name is `temp` until then, the name `path`. If that name has a
/// file already, the new one is on the disk before it takes the old one's place, so that
/// neither a full disk nor a crash can lose both.
pub fn settle(file: File, temp: &Path, path: &Path) -> io::Result<()> {
    let replaces = fs::symlink_metadata(path).is_ok();
    if replaces {
        sync(&file)?;
    }
    bu_sys::server::close_checked(file)?;
    fs::rename(temp, path)?;
    if !replaces {
        return Ok(());
    }
    let folder = path.parent().filter(|dir| !dir.as_os_str().is_empty());
    match File::open(folder.unwrap_or(Path::new("."))) {
        // A directory that can only be written to cannot be opened.
        Err(e) if e.kind() == ErrorKind::PermissionDenied => Ok(()),
        folder => sync(&folder?),
    }
}

/// Open a file that the input names. Only a regular file is opened: a device might never end,
/// and a pipe might wait for a writer that never comes.
pub fn named(path: &Path) -> io::Result<File> {
    let regular = |found: fs::Metadata| match found.is_file() {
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
