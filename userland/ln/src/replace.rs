//! How a link takes the place of what has its name, for this program and for the `ln` that bash
//! has as a built-in.
use bu_copy::same_entry;
use std::{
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

/// Whether a new link to `from` in the place of `to` would lose the file that it is to.
/// `old` is what `to` is now, and `leads` whether the new link is a symbolic one.
pub fn loses(from: &Path, to: &Path, old: &Metadata, leads: bool) -> bool {
    // Replacing the only name of the file a symbolic link leads to loses it.
    let last_name = leads
        && old.nlink() == 1
        && from
            .metadata()
            .is_ok_and(|m| (m.dev(), m.ino()) == (old.dev(), old.ino()));
    // If nothing can tell, it would.
    last_name || same_entry(from, to).unwrap_or(true)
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
