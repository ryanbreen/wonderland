//! POSIX open(O_EXCL), link, rename and fsync. Check write access on the
//! original inode before using the directory's rename permission.
use super::access::{closed, pass_access, pass_attributes, Heir};
use std::{
    fmt,
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Read, Seek, Write},
    os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

struct Stage(PathBuf);
impl Drop for Stage {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn same(a: &Metadata, b: &Metadata) -> bool {
    (a.dev(), a.ino()) == (b.dev(), b.ino())
}

pub(crate) fn save_recovery(
    dir: &Path,
    target: &Path,
    current: &Path,
    bytes: &[u8],
) -> io::Result<()> {
    // POSIX ed, Asynchronous Events. Reject a destination that names
    // the remembered file, even if the editor opened it through a symlink.
    match fs::symlink_metadata(target) {
        Ok(old) if old.is_file() && !fs::metadata(current).is_ok_and(|m| same(&m, &old)) => {}
        Ok(_) => return Err(io::Error::other("Recovery path in use")),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let tmp = dir.join(format!(".bu-lines-{}", std::process::id()));
    let mut copy = closed(&tmp)?;
    let guard = Stage(tmp);
    copy.write_all(bytes)?;
    copy.sync_all()?;
    fs::rename(&guard.0, target)
}

/// How a file gets its new text: Vim's reference manual, backupcopy.
#[derive(Default)]
pub(crate) struct Way {
    /// Write over the old text, or put a new file in the place of the old one. With neither,
    /// a new file is put there if nothing but the text changes with it.
    pub over: Option<bool>,
    /// Put a new file in the place of a symbolic link, or of one of more hard links.
    pub breaks: (bool, bool),
    pub old: Old,
    /// Write even if the old text cannot be kept, for :w!.
    pub forced: bool,
}

/// Where the old text is while the new one is written over it: Vim's reference manual,
/// backup-table.
#[derive(Default)]
pub(crate) enum Old {
    /// Nowhere, because nobody wants a copy.
    #[default]
    Nowhere,
    /// In the backup that is there already, and stays.
    Kept(PathBuf),
    /// In a copy with the first of these names that can be made. It goes after the writing.
    Copied(Vec<PathBuf>),
}

/// Why a file was not saved, where that is no error of the system.
#[derive(Debug)]
pub(crate) enum Unsaved {
    /// There is no copy of the old text, so nothing was written. The error is of the last try.
    NoCopy(io::Error),
    /// The file has some of the new text, and the old one did not come back. A copy may have it.
    Damaged(Option<PathBuf>),
}
impl fmt::Display for Unsaved {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoCopy(_) => write!(f, "{}", super::confirm::NO_BACKUP),
            Self::Damaged(None) => write!(f, "The file is damaged"),
            Self::Damaged(Some(copy)) => {
                let copy = copy.display();
                write!(f, "The file is damaged, and its old text is in \"{copy}\"")
            }
        }
    }
}
impl std::error::Error for Unsaved {}
impl Unsaved {
    pub(crate) fn of(error: &io::Error) -> Option<&Self> {
        error.get_ref()?.downcast_ref()
    }
}

/// Copy a file to a new one that is as open as the file, or less. It is on the disk then.
pub(crate) fn copy_to(from: &Path, to: &Path) -> io::Result<()> {
    let mut file = closed(to)?;
    let mut fill = || {
        let mut old = File::open(from)?;
        io::copy(&mut old, &mut file)?;
        let _ = pass_attributes(&old, &file);
        pass_access(from, &old.metadata()?, &file, Heir::Copy)?;
        file.sync_all()
    };
    fill().inspect_err(|_| {
        let _ = fs::remove_file(to);
    })?;
    sync_name(to);
    Ok(())
}

/// Have the name of a file on the disk too. Not every file system does that.
pub(crate) fn sync_name(path: &Path) {
    let folder = path.parent().filter(|dir| !dir.as_os_str().is_empty());
    let _ = File::open(folder.unwrap_or(Path::new("."))).and_then(|dir| dir.sync_all());
}

/// Copy a file to one of some names, or to one like it, because what has the name already is not
/// ours: Vim's reference manual, backup-table.
fn copy_beside(from: &Path, names: &[PathBuf]) -> io::Result<PathBuf> {
    let mut error = io::Error::from(io::ErrorKind::NotFound);
    for name in names {
        let mut other = name.as_os_str().to_owned();
        other.push(format!(".{}", std::process::id()));
        for to in [name.clone(), other.into()] {
            match copy_to(from, &to) {
                Ok(()) => return Ok(to),
                Err(e) => error = e,
            }
            if error.kind() != io::ErrorKind::AlreadyExists {
                break;
            }
        }
    }
    Err(error)
}

pub(crate) fn replace(
    path: &Path,
    way: &Way,
    mut write: impl FnMut(&mut File) -> io::Result<()>,
) -> io::Result<()> {
    // Follow descriptor links by opening them directly. A pipe may have
    // no canonical pathname, and streams cannot be staged or renamed.
    let old = match fs::metadata(path) {
        Ok(m) if !m.is_dir() => {
            let mut f = OpenOptions::new().write(true).open(path)?;
            let opened = f.metadata()?;
            let kind = opened.file_type();
            if kind.is_fifo() || kind.is_char_device() || kind.is_block_device() {
                return write(&mut f);
            }
            if !m.is_file() || !same(&m, &opened) {
                return Err(io::Error::other("File changed"));
            }
            Some((m, f))
        }
        Ok(_) => return Err(io::ErrorKind::IsADirectory.into()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    let link = fs::symlink_metadata(path).ok().filter(Metadata::is_symlink);
    // A link that is broken is replaced itself.
    let link_breaks = way.over == Some(false) || way.breaks.0;
    let broken = link.as_ref().filter(|_| link_breaks && old.is_some());
    let target = if link.is_some() && broken.is_none() {
        fs::canonicalize(path)?
    } else {
        path.to_owned()
    };
    let tmp = target.with_file_name(format!(".bu-lines-{}", std::process::id()));
    if tmp == target {
        return Err(io::Error::other("Temporary name conflict"));
    }
    let Some((meta, original)) = old else {
        // open(2): normal creation permissions filtered by umask for a new document.
        let mut stage = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o666)
            .open(&tmp)?;
        let guard = Stage(tmp);
        write(&mut stage)?;
        stage.sync_all()?;
        // Publish only if nobody created this name during the write.
        return fs::hard_link(&guard.0, &target);
    };
    // Whether the new file comes there although it cannot be all that the old one was.
    let several = meta.nlink() > 1 && link.is_none();
    let anyway = way.over == Some(false) || broken.is_some() || way.breaks.1 && several;
    // Renaming one of several links would split them.
    if !anyway && (way.over == Some(true) || meta.nlink() != 1) {
        return in_place(&target, original, way, write);
    }
    let mut stage = match closed(&tmp) {
        Ok(stage) => stage,
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
            return in_place(&target, original, way, write);
        }
        Err(e) => return Err(e),
    };
    let guard = Stage(tmp);
    write(&mut stage)?;
    stage.sync_all()?;
    let current = fs::symlink_metadata(&target)?;
    let known = broken.unwrap_or(&meta);
    if !same(&current, known) || current.nlink() != known.nlink() {
        return Err(io::Error::other("File changed"));
    }
    // The original is open for writing only. What nobody can read cannot be written in place
    // either.
    let passed = File::open(path).map_or(true, |old| pass_attributes(&old, &stage).is_ok());
    let alike = pass_access(path, &meta, &stage, Heir::Text)?;
    if anyway || alike && passed {
        return fs::rename(&guard.0, &target);
    }
    drop((stage, guard));
    in_place(&target, original, way, write)
}

/// Write a file whose mode forbids it, for :w!. One of this account is opened for writing for
/// that time. One of another account makes room for a new file, if the folder lets it, and if
/// no other name leads to it: Vim's reference manual, write-readonly.
pub(crate) fn overrule(path: &Path, way: &Way, bytes: &[u8]) -> io::Result<()> {
    let refused = || io::Error::from(io::ErrorKind::PermissionDenied);
    let old = fs::metadata(path)?;
    if !old.is_file() {
        return Err(refused());
    }
    let mode = old.mode() & 0o7777;
    if old.uid() == bu_sys::user_ids().1 {
        if mode & 0o200 != 0 {
            // Something other than the mode forbids it.
            return Err(refused());
        }
        let set = |mode| {
            let mode = std::os::unix::fs::PermissionsExt::from_mode(mode);
            fs::set_permissions(path, mode)
        };
        set(mode & 0o777 | 0o200)?;
        let written = replace(path, way, |f| f.write_all(bytes));
        // chmod(2): set-ID bits come back only where the text is still the old one.
        let kept = set(if written.is_ok() { mode & 0o777 } else { mode });
        return written.and(kept);
    }
    if !fs::symlink_metadata(path)?.is_file() || old.nlink() != 1 {
        return Err(refused());
    }
    let tmp = path.with_file_name(format!(".bu-lines-{}", std::process::id()));
    let mut stage = closed(&tmp)?;
    let guard = Stage(tmp);
    stage.write_all(bytes)?;
    pass_access(path, &old, &stage, Heir::Text)?;
    stage.sync_all()?;
    if !same(&fs::symlink_metadata(path)?, &old) {
        return Err(io::Error::other("File changed"));
    }
    fs::rename(&guard.0, path)
}

/// Write over the old text, which is on the disk elsewhere until the new one is.
fn in_place(
    target: &Path,
    mut original: File,
    way: &Way,
    mut write: impl FnMut(&mut File) -> io::Result<()>,
) -> io::Result<()> {
    let mut source = File::open(target)?;
    if !same(&source.metadata()?, &original.metadata()?) {
        return Err(io::Error::other("File changed"));
    }
    let mut text = Vec::new();
    source.read_to_end(&mut text)?;
    let made = match &way.old {
        Old::Copied(names) => match copy_beside(target, names) {
            Ok(copy) => Some(copy),
            Err(_) if way.forced => None,
            Err(e) => return Err(io::Error::other(Unsaved::NoCopy(e))),
        },
        _ => None,
    };
    let update = write(&mut original)
        .and_then(|()| original.stream_position())
        .and_then(|len| original.set_len(len))
        .and_then(|()| original.sync_all());
    if update.is_err() {
        // The room that the new text took is free before the old one needs it.
        let back = original
            .set_len(text.len() as u64)
            .and_then(|()| original.rewind())
            .and_then(|()| original.write_all(&text))
            .and_then(|()| original.sync_all());
        if back.is_err() {
            let copy = match &way.old {
                Old::Kept(copy) => Some(copy.clone()),
                _ => made,
            };
            return Err(io::Error::other(Unsaved::Damaged(copy)));
        }
    }
    if let Some(copy) = made {
        let _ = fs::remove_file(copy);
    }
    update
}
