//! --fake-super: the owner, the mode, and the device number of a file, kept in an extended attribute by a
//! user who may not set them. A link, a device, and the like is a plain file then, and a link's target is in it.
use crate::{
    attrs::{reach, set_xattr, xattr, remove_xattr, Look},
    tree::Tree,
};
use bu_rsync::list::{self, Entry};
use std::{io, path::Path};

/// Where the values are.
const NAME: &[u8] = b"user.rsync.%stat";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Kept {
    pub mode: u32,
    pub device: (u32, u32),
    pub uid: u32,
    pub gid: u32,
}
fn parse(text: &[u8]) -> Option<Kept> {
    let text = std::str::from_utf8(text).ok()?;
    let mut parts = text.split([' ', ',', ':']);
    let mode = u32::from_str_radix(parts.next()?, 8).ok()?;
    let mut number = || parts.next()?.parse().ok();
    Some(Kept { mode, device: (number()?, number()?), uid: number()?, gid: number()? })
}
pub fn kept(at: &Path) -> Option<Kept> {
    parse(&xattr(at, NAME).ok()?)
}
/// Put what is kept for a file in the place of its status.
pub fn read(tree: &mut Tree, name: &[u8], e: &mut Entry) {
    let (dir, base) = Tree::split(name);
    let full = tree.full(name);
    let Ok(dir) = tree.folder(dir) else { return };
    if let Some(kept) = kept(&reach(dir, base, || full)) {
        (e.mode, e.device, e.uid, e.gid) = (kept.mode, kept.device, kept.uid, kept.gid);
    }
}
/// The same for the status of a file that the receiver has.
pub fn look(at: &Path, look: &mut Look) {
    if let Some(kept) = kept(at) {
        (look.mode, look.device, look.uid, look.gid) = (kept.mode, kept.device, kept.uid, kept.gid);
    }
}
/// The mode that the file itself has.
pub fn own_mode(mode: u32) -> u32 {
    mode & 0o777 | if mode & list::KIND == list::FOLDER { 0o700 } else { 0o600 }
}
/// Keep the values for the file, whose own status is LOOK. Nothing is kept if that says the same.
pub fn write(at: &Path, kept: Kept, look: &Look) -> io::Result<()> {
    if (look.mode, look.uid, look.gid) == (kept.mode, kept.uid, kept.gid) {
        if self::kept(at).is_some() {
            remove_xattr(at, NAME)?;
        }
        return Ok(());
    }
    let (major, minor) = kept.device;
    let text = format!("{:o} {major},{minor} {}:{}", kept.mode, kept.uid, kept.gid);
    set_xattr(at, NAME, text.as_bytes())
}
