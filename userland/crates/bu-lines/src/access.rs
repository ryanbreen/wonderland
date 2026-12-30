//! Who may use a new file that has the text of another one: the owner, the group, the permissions,
//! and the access control list. Vim's reference manual, ACL, xattr, and backupcopy.
use bu_sys::{acl, xattr};
use std::{
    fs::{self, File, Metadata, OpenOptions},
    io,
    os::unix::fs::{fchown, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::Path,
};

/// Make a file that nobody else can open until `pass_access` says who may.
pub(crate) fn closed(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    // On macOS a folder can give the files in it a list that lets others in. On Linux the mode
    // is above such a list.
    #[cfg(target_os = "macos")]
    if let Err(error) = extended(&file, None) {
        let _ = fs::remove_file(path);
        return Err(error);
    }
    Ok(file)
}

#[cfg(target_os = "macos")]
fn extended(file: &File, from: Option<&Path>) -> io::Result<()> {
    acl::Held::from(file.try_clone()?).copy_extended(from)
}

/// EOPNOTSUPP and ENOTSUP of Linux and Breenix, Darwin, and FreeBSD.
fn unsupported(error: &io::Error) -> bool {
    matches!(error.raw_os_error(), Some(95 | 45 | 102))
}

/// The names of the extended attributes of a file, without the list, which is `pass_list`'s. One
/// that cannot have any has none.
fn attributes(file: &File) -> io::Result<Vec<Vec<u8>>> {
    let names = match sized(|names| xattr::list(file, names)) {
        Err(e) if unsupported(&e) => return Ok(Vec::new()),
        names => names?,
    };
    let names = names.split(|&b| b == 0);
    let names = names.filter(|name| !name.is_empty() && *name != acl::ACCESS);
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

/// Give a file the access control list of another one, or none where that has none. A list says
/// what the owner and the group may do too, so that it fits only one with the same ones.
#[cfg(target_os = "macos")]
fn pass_list(from: &Path, to: &File, _: bool) -> io::Result<()> {
    // Here it names all whom it is about.
    extended(to, Some(from))
}
#[cfg(not(target_os = "macos"))]
fn pass_list(from: &Path, to: &File, fits: bool) -> io::Result<()> {
    let list = match acl::get(from, false, true) {
        Err(e) if unsupported(&e) => Ok(None),
        list => list,
    };
    if let (Ok(Some(list)), true) = (&list, fits) {
        return acl::set_open(to, false, list);
    }
    // The folder can have given it one of its own.
    match acl::remove_open(to, false) {
        Err(e) if !unsupported(&e) => return Err(e),
        _ => {}
    }
    match list? {
        Some(_) => Err(io::ErrorKind::Unsupported.into()),
        None => Ok(()),
    }
}

/// What a new file is to the one that it gets its access from.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Heir {
    /// It takes its place, with new text.
    Text,
    /// It has the old text, or parts of it, under another name.
    Copy,
}

/// Open a file that `closed` made to those who can open another one, and to nobody else. Returns
/// whether the two are alike then. What cannot be passed on lets nobody in.
pub(crate) fn pass_access(from: &Path, old: &Metadata, to: &File, heir: Heir) -> io::Result<bool> {
    let new = to.metadata()?;
    // Only root can give a file away.
    let owned = old.uid() == new.uid() || fchown(to, Some(old.uid()), None).is_ok();
    let shared = old.gid() == new.gid() || fchown(to, None, Some(old.gid())).is_ok();
    let listed = pass_list(from, to, owned && shared).is_ok();
    // chmod(2): do not restore set-ID bits on modified content, and nobody is another user by
    // running a copy.
    let mode = old.mode() & 0o777;
    // Those of the old group are among all others then.
    let all = mode & mode >> 3 & 7;
    let mode = match (listed && (owned || heir == Heir::Text), shared) {
        (false, _) => 0o600,
        (_, true) => mode,
        (_, false) => mode & 0o700 | all << 3 | all,
    };
    to.set_permissions(fs::Permissions::from_mode(mode))?;
    Ok(owned && shared && listed)
}
