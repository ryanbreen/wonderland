//! How a link takes the place of what has its name, for this program and for the `ln` that bash
//! has as a built-in.
use std::{
    ffi::OsString,
    fs::{self, Metadata},
    io,
    os::unix::fs::MetadataExt,
    path::Path,
};

pub(crate) fn parent_dir(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

/// The directory of an entry and its name there, however its path is spelled.
pub(crate) fn place(path: &Path) -> Option<(u64, u64, OsString)> {
    let parent = parent_dir(path).metadata().ok()?;
    Some((parent.dev(), parent.ino(), path.file_name()?.to_owned()))
}

/// Whether two spellings name one directory entry. Other links to the same
/// inode are separate entries, which can be replaced without losing the file.
pub(crate) fn same_entry(a: &Path, b: &Path) -> bool {
    a.file_name() == b.file_name() && place(a).is_some_and(|a| place(b) == Some(a))
}

/// Whether a new link to `from` in the place of `to` would lose the file that it is to.
/// `old` is what `to` is now, and `leads` whether the new link is a symbolic one.
pub fn loses(from: &Path, to: &Path, old: &Metadata, leads: bool) -> bool {
    // Replacing the only name of the file a symbolic link leads to loses it.
    let last_name = leads
        && old.nlink() == 1
        && from
            .metadata()
            .is_ok_and(|m| (m.dev(), m.ino()) == (old.dev(), old.ino()));
    last_name || same_entry(from, to)
}

/// Make a link under a name of its own in the directory of `to`, and let `change` put it there.
/// If the link cannot be made, `to` keeps what it has.
pub fn staged(
    to: &Path,
    create: impl FnOnce(&Path) -> io::Result<()>,
    change: impl FnOnce(&Path) -> io::Result<()>,
) -> io::Result<()> {
    let temp = parent_dir(to).join(format!(".ln-{}", std::process::id()));
    create(&temp)?;
    let result = change(&temp);
    // A rename between two links to one inode succeeds but keeps both names.
    let _ = fs::remove_file(temp);
    result
}
