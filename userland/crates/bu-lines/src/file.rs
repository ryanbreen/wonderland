//! POSIX open(O_EXCL), link, rename and fsync. Check write access on the
//! original inode before using the directory's rename permission.
use bu_sys::xattr;
use std::{
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Read, Seek, Write},
    os::unix::fs::{fchown, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt},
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
    let mut copy = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)?;
    let guard = Stage(tmp);
    copy.write_all(bytes)?;
    copy.sync_all()?;
    fs::rename(&guard.0, target)
}

/// How a file gets its new text: Vim's reference manual, backupcopy.
#[derive(Clone, Copy, Default)]
pub(crate) struct Way {
    /// Write over the old text, or put a new file in the place of the old one. With neither,
    /// a new file is put there if nothing but the text changes with it.
    pub over: Option<bool>,
    /// Put a new file in the place of a symbolic link, or of one of more hard links.
    pub breaks: (bool, bool),
}

/// The names of the extended attributes of a file. One that cannot have any has none.
fn attributes(file: &File) -> io::Result<Vec<Vec<u8>>> {
    // EOPNOTSUPP and ENOTSUP of Linux and Breenix, Darwin, and FreeBSD.
    let unsupported = |e: &io::Error| matches!(e.raw_os_error(), Some(95 | 45 | 102));
    let names = match sized(|names| xattr::list(file, names)) {
        Err(e) if unsupported(&e) => return Ok(Vec::new()),
        names => names?,
    };
    let names = names.split(|&b| b == 0).filter(|name| !name.is_empty());
    Ok(names.map(<[u8]>::to_vec).collect())
}
/// Read what tells its size only when it is read.
fn sized(read: impl Fn(&mut [u8]) -> io::Result<usize>) -> io::Result<Vec<u8>> {
    const ERANGE: i32 = 34;
    let mut value = vec![0; 1 << 10];
    loop {
        match read(&mut value) {
            Ok(len) => {
                value.truncate(len);
                return Ok(value);
            }
            // xattr(7): neither a list nor a value is larger than that on Linux.
            Err(e) if e.raw_os_error() == Some(ERANGE) && value.len() < 1 << 24 => {
                value.resize(value.len() * 4, 0);
            }
            Err(e) => return Err(e),
        }
    }
}
/// Give a file the extended attributes of another one, and no others.
pub(crate) fn pass_attributes(from: &File, to: &File) -> io::Result<()> {
    let names = attributes(from)?;
    for name in attributes(to)?.iter().filter(|name| !names.contains(name)) {
        // One that the system gives each file stays.
        let _ = xattr::remove(to, name);
    }
    for name in &names {
        let value = sized(|value| xattr::get(from, name, value))?;
        if sized(|value| xattr::get(to, name, value)).is_ok_and(|there| there == value) {
            continue;
        }
        xattr::set(to, name, &value)?;
    }
    Ok(())
}

pub(crate) fn replace(
    path: &Path,
    way: Way,
    write: impl FnOnce(&mut File) -> io::Result<()>,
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
    // open(2): private while staging existing content, normal creation
    // permissions filtered by umask for a new document.
    let mut stage = match OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(if old.is_some() { 0o600 } else { 0o666 })
        .open(&tmp)
    {
        Ok(stage) => stage,
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
            let Some((_, original)) = old else {
                return Err(e);
            };
            return in_place(&target, original, write);
        }
        Err(e) => return Err(e),
    };
    let guard = Stage(tmp);
    write(&mut stage)?;
    stage.sync_all()?;
    let Some((meta, original)) = old else {
        // Publish only if nobody created this name during the write.
        return fs::hard_link(&guard.0, &target);
    };
    let current = fs::symlink_metadata(&target)?;
    let known = broken.unwrap_or(&meta);
    if !same(&current, known) || current.nlink() != known.nlink() {
        return Err(io::Error::other("File changed"));
    }
    // Whether the new file comes there although it cannot be all that the old one was.
    let several = meta.nlink() > 1 && link.is_none();
    let anyway = way.over == Some(false) || broken.is_some() || way.breaks.1 && several;
    if anyway || way.over.is_none() && meta.nlink() == 1 {
        let new = stage.metadata()?;
        let owner = (meta.uid(), meta.gid());
        let owned = owner == (new.uid(), new.gid())
            || fchown(&stage, Some(owner.0), Some(owner.1)).is_ok();
        let shared = owned || owner.1 == new.gid() || fchown(&stage, None, Some(owner.1)).is_ok();
        // chmod(2): do not restore set-ID bits on modified content. Another group gets no more
        // than everybody has.
        let mode = match shared {
            true => meta.mode() & 0o777,
            false => meta.mode() & 0o707 | (meta.mode() & 7) << 3,
        };
        stage.set_permissions(fs::Permissions::from_mode(mode))?;
        // The original is open for writing only.
        let passed = match File::open(path) {
            Ok(old) => pass_attributes(&old, &stage).is_ok(),
            // What nobody can read cannot be written in place either.
            Err(_) => true,
        };
        if anyway || owned && passed {
            return fs::rename(&guard.0, &target);
        }
    }
    // Renaming one of several links would split them. Keep the inode,
    // defer truncation and retain the original bytes for error recovery.
    stage.rewind()?;
    in_place(&target, original, |f| io::copy(&mut stage, f).map(|_| ()))
}

/// Write a file whose mode forbids it, for :w!. One of this account is opened for writing for
/// that time. One of another account makes room for a new file, if the folder lets it, and if
/// no other name leads to it: Vim's reference manual, write-readonly.
pub(crate) fn overrule(path: &Path, way: Way, bytes: &[u8]) -> io::Result<()> {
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
        let set = |mode| fs::set_permissions(path, fs::Permissions::from_mode(mode));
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
    let mut stage = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)?;
    let guard = Stage(tmp);
    stage.write_all(bytes)?;
    let shared =
        stage.metadata()?.gid() == old.gid() || fchown(&stage, None, Some(old.gid())).is_ok();
    // Another group gets no more than everybody has.
    let mode = match shared {
        true => mode & 0o777,
        false => mode & 0o707 | (mode & 0o007) << 3,
    };
    stage.set_permissions(fs::Permissions::from_mode(mode))?;
    stage.sync_all()?;
    if !same(&fs::symlink_metadata(path)?, &old) {
        return Err(io::Error::other("File changed"));
    }
    fs::rename(&guard.0, path)
}

fn in_place(
    target: &Path,
    mut original: File,
    write: impl FnOnce(&mut File) -> io::Result<()>,
) -> io::Result<()> {
    let mut source = File::open(target)?;
    if !same(&source.metadata()?, &original.metadata()?) {
        return Err(io::Error::other("File changed"));
    }
    let mut backup = Vec::new();
    source.read_to_end(&mut backup)?;
    let update = write(&mut original)
        .and_then(|()| original.stream_position())
        .and_then(|len| original.set_len(len))
        .and_then(|()| original.sync_all());
    if let Err(err) = update {
        original.rewind()?;
        original.write_all(&backup)?;
        original.set_len(backup.len() as u64)?;
        original.sync_all()?;
        return Err(err);
    }
    Ok(())
}
