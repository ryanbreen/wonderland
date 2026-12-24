//! Byte-oriented attribute access for a file name or a pinned restore target.
use super::*;
use std::fs::File;

// Named, not a glob: `use super::*` above also brings the crate's private `get` and `set`
// commands, and two glob imports of one name are ambiguous.
pub use bu_sys::xattr::path::{get, list, remove, set};
pub use bu_sys::xattr::set as set_fd;

/// Pin each component before examining the next. Never reopen a validated
/// path by name, since a symlink could have replaced one of its parents.
pub fn physical_set(path: &Path, name: &[u8], value: &[u8]) -> io::Result<()> {
    let mut parent: Option<File> = None;
    let mut parts = path.components().peekable();
    while let Some(part) = parts.next() {
        let entry = bu_sys::Entry {
            parent: parent.as_ref(),
            name: Path::new(part.as_os_str()),
        };
        if parts.peek().is_none() {
            return set_fd(&entry.open_read_nofollow()?, name, value);
        }
        parent = Some(entry.pin_directory_nofollow()?);
    }
    Err(io::ErrorKind::InvalidInput.into())
}
