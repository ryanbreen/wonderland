//! --fake-super: the owner, the mode, and the device number of a file, kept in an extended attribute by a
//! user who may not set them. A link, a device, and the like is a plain file then, and a link's target is in it.
use crate::{
    attrs::{reach, set_xattr, xattr, remove_xattr, At, Look},
    tree::Tree,
};
use bu_rsync::{
    attrs::{Acl, Named},
    list::{self, Entry},
};
use std::io;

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
pub fn kept(at: &At) -> Option<Kept> {
    parse(&xattr(at, NAME).ok()?)
}
const NONE: u32 = 0x80;
const USER: u32 = 1 << 31;
fn acl_name(default: bool) -> &'static [u8] {
    if default { b"user.rsync.%dacl" } else { b"user.rsync.%aacl" }
}
/// The access list that is kept for a file: four numbers for the owner, the group, the mask, and the others, and
/// two for each name.
pub fn acl(at: &At, default: bool) -> Acl {
    let bytes = xattr(at, acl_name(default)).unwrap_or_default();
    let mut numbers = bytes.chunks_exact(4).map(|four| u32::from_le_bytes([four[0], four[1], four[2], four[3]]));
    let mut one = || numbers.next().filter(|n| *n != NONE).map(|n| crate::attrs::bits(n, 0));
    let mut acl = Acl { user: one(), group: one(), mask: one(), other: one(), named: Vec::new() };
    while let (Some(id), Some(access)) = (numbers.next(), numbers.next()) {
        acl.named.push(Named { id, is_user: access & USER != 0, access: crate::attrs::bits(access, 0), name: None });
    }
    acl
}
pub fn set_acl(at: &At, acl: Option<&Acl>, default: bool) -> io::Result<()> {
    let name = acl_name(default);
    let Some(acl) = acl.filter(|acl| **acl != Acl::default()) else {
        return if xattr(at, name).is_ok() { remove_xattr(at, name) } else { Ok(()) };
    };
    let first = [acl.user, acl.group, acl.mask, acl.other].map(|one| one.map_or(NONE, u32::from));
    let named = acl.named.iter().flat_map(|one| [one.id, u32::from(one.access) | if one.is_user { USER } else { 0 }]);
    let bytes: Vec<u8> = first.into_iter().chain(named).flat_map(u32::to_le_bytes).collect();
    set_xattr(at, name, &bytes)
}
/// Put what is kept for a file in the place of its status.
pub fn read(tree: &mut Tree, name: &[u8], e: &mut Entry) {
    let (dir, base) = Tree::split(name);
    let full = tree.full(name);
    let Ok(dir) = tree.folder(dir) else { return };
    if let Some(kept) = reach(dir, base, || full).ok().and_then(|at| kept(&at)) {
        (e.mode, e.device, e.uid, e.gid) = (kept.mode, kept.device, kept.uid, kept.gid);
    }
}
/// The same for the status of a file that the receiver has.
pub fn look(at: &At, look: &mut Look) {
    if let Some(kept) = kept(at) {
        (look.mode, look.device, look.uid, look.gid) = (kept.mode, kept.device, kept.uid, kept.gid);
    }
}
/// The mode that the file itself has.
pub fn own_mode(mode: u32) -> u32 {
    mode & 0o777 | if mode & list::KIND == list::FOLDER { 0o700 } else { 0o600 }
}
/// Keep the values for the file, whose own status is LOOK. Nothing is kept if that says the same.
pub fn write(at: &At, kept: Kept, look: &Look) -> io::Result<()> {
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
