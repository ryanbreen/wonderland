//! Inodes whose type cannot be right. What the names say, and what the blocks
//! hold, shows which one it was, so that no file is read as a directory and none
//! is thrown away because a few bits are wrong.
use super::super::files::{has_extents, is_inline, length, mode};
use super::super::layout::*;
use super::super::*;
use super::folders::entry;
use super::inodes::kind;
use super::volume::Volume;
use super::Problem;
use crate::crc::inode_sum;

/// The types as directory entries number them: how a mode has them, and what
/// they are called.
const TYPES: [(usize, &str); 8] = [
    (0, "nothing known"),
    (8, "a regular file"),
    (4, "a directory"),
    (2, "a character device"),
    (6, "a block device"),
    (1, "a FIFO"),
    (12, "a socket"),
    (10, "a symbolic link"),
];
/// Flags that no program sets.
const UNUSUAL: usize = 0x8000_2000;

/// The mode with another type. Permissions stay unless the mode as a whole is
/// doubtful: more than one bit of the type was wrong, and nothing says which.
fn typed(mode: usize, now: u8, right: u8) -> usize {
    let bits = TYPES[usize::from(right)].0;
    let few = (mode >> 12 ^ bits).count_ones() == 1 && mode & 0o7000 == 0;
    let mask = match (now, right) {
        (0, _) if !few => 0o700,
        (_, 2) => 0o1777,
        _ => 0o777,
    };
    bits << 12 | mode & mask
}
/// Whether a block begins with the entries of a directory for itself and for the
/// one above it.
pub(super) fn begins(b: &[u8], n: usize) -> bool {
    let named =
        |at, name: &[u8]| entry(b, at).filter(|&(_, _, len)| b[at + 8..at + 8 + len] == *name);
    named(0, b".").is_some_and(|(own, length, _)| own == n && length == 12)
        && named(12, b"..").is_some()
}

impl Volume<'_> {
    /// Whether an inode that says it is in use holds nothing that can be true.
    pub fn is_junk(&self, inode: &[u8]) -> bool {
        let flags = long(inode, 32);
        let blocks = self.disk.blocks;
        let tree = word(inode, 40) == 0xf30a;
        let astray = inode[40..100]
            .chunks_exact(4)
            .filter(|pointer| long(pointer, 0) >= blocks)
            .count();
        let size = long(inode, 4) | long(inode, 108) << 32;
        let signs = [
            kind(inode) == 0,
            flags & (UNUSUAL | self.foreign()) != 0
                || flags & HOLDS_VALUE != 0 && !self.has_values()
                || flags & VERIFIED != 0 && self.disk.restrict() & VERITY == 0,
            long(inode, 20) != 0,
            self.disk.held(inode) > blocks,
            size > self.disk.size << 32,
            long(inode, 112) != 0,
            match kind(inode) {
                _ if is_inline(inode) => false,
                0..=2 if has_extents(inode) => !tree,
                0..=2 => astray > 2,
                _ => has_extents(inode) && !tree,
            },
        ];
        signs.into_iter().filter(|&sign| sign).count() > 2
    }
    /// Whether the type of an inode does not fit the rest of it.
    pub fn is_doubtful(&mut self, n: usize, inode: &[u8]) -> Result<bool> {
        if self.disk.has_sums() && inode_sum(self.disk.seed, n, inode) != stored_sum(inode) {
            return Ok(true);
        }
        let kind = kind(inode);
        let size = long(inode, 4);
        let bare = self.is_bare(inode);
        let fast = self.disk.fast_link(inode).is_some();
        Ok(match kind {
            0 => true,
            // The size of these is asked about later.
            1 | 2 if is_inline(inode) => false,
            1 => bare && size < 60 && !has_extents(inode) && inode[40..100].iter().any(|&b| b != 0),
            2 => size == 0 || !size.is_multiple_of(self.disk.size),
            7 => !self.is_link(inode, fast)?,
            _ => size != 0 || !bare,
        })
    }
    /// Whether an inode is a symbolic link but for its size: a target and nothing
    /// else lies where it belongs. One in a block of its own could be a text as well,
    /// and all systems but few give each link all permissions. A number in the inode
    /// can be that of a device, or lead to a block of a file.
    fn is_almost_link(&mut self, n: usize, inode: &[u8]) -> Result<bool> {
        if long(inode, 32) & ENCRYPTED != 0 {
            return Ok(false);
        }
        let parts = self.lead(n, inode)?;
        let mut data = parts.iter().filter(|part| part.first.is_some());
        let (target, least) = match (data.next(), data.next()) {
            (None, _) => (inode[40..100].to_vec(), 1),
            (Some(part), None) if part.first == Some(0) && part.count == 1 => {
                if mode(inode) & 0o777 != 0o777 {
                    return Ok(false);
                }
                (self.block(part.block)?, 60)
            }
            _ => return Ok(false),
        };
        let size = target.iter().position(|&c| c == 0).unwrap_or(0);
        let number = least > 1 || self.exists(long(inode, 40), 1);
        Ok(size >= least
            && (!number || target[..size].iter().all(|&c| c >= b' '))
            && target[size..].iter().all(|&c| c == 0))
    }
    /// The type that an inode had, if it is not the one that it has now.
    pub fn better_type(&mut self, n: usize, inode: &[u8]) -> Result<Option<u8>> {
        let kind = kind(inode);
        let names = self.names()?[n] & !1;
        let named = (names.count_ones() == 1).then(|| names.trailing_zeros() as u8);
        if named == Some(kind) {
            return Ok(None);
        }
        let weak = matches!(kind, 0 | 3..=6);
        let folder = self.holds_folder(n, inode)?;
        if let Some(named) = named {
            let fits = match named {
                1 => !folder,
                2 => folder || weak,
                7 => {
                    let mut link = inode.to_vec();
                    put(&mut link, 0, typed(mode(inode), kind, 7));
                    let fast = self.disk.fast_link(&link).is_some();
                    self.is_link(&link, fast)?
                }
                _ => length(inode) == 0 && self.is_bare(inode),
            };
            if fits {
                return Ok(Some(named));
            }
        }
        // Without a name to trust, only what it holds is left.
        if kind == 7 {
            // A file whose type is damaged must not go for its lack of a target.
            let fast = self.disk.fast_link(inode).is_some();
            if self.is_link(inode, fast)? || self.is_almost_link(n, inode)? {
                return Ok(None);
            }
            return Ok(Some(if folder { 2 } else { 1 }));
        }
        let mut link = inode.to_vec();
        put(&mut link, 0, typed(mode(inode), kind, 7));
        if (weak || kind == 1)
            && self.disk.fast_link(&link).is_some()
            && self.is_link(&link, true)?
        {
            return Ok(Some(7));
        }
        Ok(if !weak {
            None
        } else if folder {
            Some(2)
        } else {
            let mut file = inode.to_vec();
            put(&mut file, 0, typed(mode(inode), kind, 1));
            let parts = self.lead(n, &file)?;
            parts.iter().any(|part| part.first.is_some()).then_some(1)
        })
    }
    /// Whether the first block of an inode is that of a directory of this number.
    pub fn holds_folder(&mut self, n: usize, inode: &[u8]) -> Result<bool> {
        if is_inline(inode) {
            // The entries end where their room does, and the first number is a directory.
            let above = long(inode, 40);
            let b = self.inline_page(n)?;
            let mut at = 24;
            while let Some((_, length, _)) = entry(&b, at) {
                at += length;
            }
            return Ok(at == b.len()
                && (1..=self.inodes()).contains(&above)
                && kind(&self.inode(above)?) == 2);
        }
        let mut folder = inode.to_vec();
        put(&mut folder, 0, 0o40000);
        let parts = self.lead(n, &folder)?;
        Ok(match parts.iter().find(|part| part.first == Some(0)) {
            Some(part) => begins(&self.block(part.block)?, n),
            None => false,
        })
    }
    /// Ask whether to give an inode the type that it had.
    pub fn retype(&mut self, n: usize, inode: &mut [u8], right: u8) -> Result<bool> {
        let (now, was) = (kind(inode), mode(inode));
        let (_, what) = TYPES[usize::from(right)];
        let text = if now == 0 {
            format!("Inode {n} has invalid mode (0{was:o}), and is {what}.")
        } else {
            let (_, wrong) = TYPES[usize::from(now)];
            format!("Inode {n} has the mode of {wrong} (0{was:o}), and is {what}.")
        };
        let yes = self.must(Problem::new(text).line().stop())?;
        if yes {
            put(inode, 0, typed(was, now, right));
        }
        Ok(yes)
    }
}

#[test]
fn a_new_type_does_not_open_a_file() {
    // One bit was wrong, and the permissions are as good as before.
    assert_eq!(typed(0o644, 0, 1), 0o100644);
    // Nothing is known of a mode without a true bit.
    assert_eq!(typed(0o177777, 0, 1), 0o100700);
    assert_eq!(typed(0o46755, 2, 1), 0o100755);
    assert_eq!(typed(0o101777, 1, 2), 0o41777);
}
