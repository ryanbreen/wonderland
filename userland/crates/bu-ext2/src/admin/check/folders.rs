//! The second pass: the entries of directories, and the index of a large one.
use super::super::files::{attribute_block, has_extents, mode};
use super::super::layout::*;
use super::super::*;
use super::inodes::kind;
use super::maps::{KIND, ODD, USED};
use super::volume::Volume;
use super::{visible, Halt, Problem};
use crate::crc::crc32c;
use std::ops::Range;

/// The end of a block of entries that has a checksum: an entry of no inode.
const TAIL: usize = 12;
const TAIL_KIND: usize = 0xde00_000c;

/// The entry at a place, if it can be one: its inode, its length, and its name.
pub(super) fn entry(b: &[u8], at: usize) -> Option<(usize, usize, usize)> {
    if at + 8 > b.len() {
        return None;
    }
    let length = match word(b, at + 4) {
        // A length of 65536 does not fit.
        0 | 65535 if b.len() >= 65524 => 65536,
        length => length,
    };
    let name = usize::from(b[at + 6]);
    (length >= 12.max(8 + name) && length.is_multiple_of(4) && at + length <= b.len()).then_some((
        long(b, at),
        length,
        name,
    ))
}
/// Whether a block is one of an index, below the root: one entry of no inode
/// takes all of it.
fn is_node(b: &[u8]) -> bool {
    long(b, 0) == 0 && word(b, 4) == b.len() & 0xffff && b[6] == 0
}
/// The checksum of a block of the index whose pairs begin at a place, and where
/// it is stored, if there is room for it.
fn index_sum(b: &[u8], seed: u32, at: usize) -> Option<(usize, usize)> {
    let (room, count) = (word(b, at), word(b, at + 2));
    let tail = at + room * 8;
    (count <= room && tail + 8 <= b.len()).then(|| {
        let state = crc32c(seed, &b[..at + count * 8]);
        let state = crc32c(crc32c(state, &b[tail..tail + 4]), &[0; 4]);
        (state as usize, tail + 4)
    })
}
/// Which entry of a directory it is: the one for itself, the one for that above
/// it, or another.
#[derive(Clone, Copy, PartialEq)]
enum Place {
    Own,
    Up,
    Other,
}
/// An entry of a directory that something is wrong with.
struct Named<'a> {
    dir: usize,
    name: &'a [u8],
}

impl Volume<'_> {
    pub fn folders_pass(&mut self) -> Result<()> {
        self.pass(2)?;
        // The first blocks of all directories come before the others, each in the
        // order of the disk.
        let mut pages = std::mem::take(&mut self.pages);
        pages.sort_unstable_by_key(|page| (page.index != 0, page.block));
        for page in &pages {
            for i in 0..page.count {
                let block = page.block + if page.block == 0 { 0 } else { i };
                self.page(page.node, page.index + i, block)?;
            }
        }
        if self.tally.hidden && !self.looks() {
            return Ok(());
        }
        for page in pages.iter().filter(|page| page.index == 0) {
            let inode = self.inode(page.node)?;
            if self.is_indexed(&inode) {
                self.index(page.node, &inode)?;
            }
        }
        if self.large && self.disk.restrict() & LARGE_FILE == 0 {
            let text = "Filesystem contains large files, but lacks LARGE_FILE flag in superblock.";
            if self.ask(Problem::new(text).line())? {
                let features = self.disk.restrict() | LARGE_FILE;
                put32(&mut self.disk.sb, 100, features);
            }
        }
        Ok(())
    }
    /// Check the way that the index of a large directory leads to its blocks. The
    /// names behind it are not hashed again.
    fn index(&mut self, n: usize, inode: &[u8]) -> Result<()> {
        let Some(blocks) = self.blocks_of(n, inode) else {
            return Ok(());
        };
        let seed = self.seed(n, inode);
        let mut flaw = self.index_flaw(n, seed, &blocks)?;
        if flaw.is_none() && self.unsure.contains(&n) {
            flaw = Some(format!(
                "Problem in HTREE directory inode {n}: names in a block that failed its checksum may not fit"
            ));
        }
        if let Some(text) = flaw {
            self.unindex(n, text)?;
        }
        Ok(())
    }
    /// Ask whether a directory should do without its index.
    fn unindex(&mut self, n: usize, text: String) -> Result<()> {
        if self.ask(Problem::new(text).line().index())? {
            self.edit_inode(n, |inode| {
                let flags = long(inode, 32) & !0x1000;
                put32(inode, 32, flags);
            })?;
            self.flatten(n)?;
        }
        Ok(())
    }
    /// Check what the first block of an index says about it.
    pub fn index_root(&mut self, n: usize, inode: &mut Vec<u8>, first: usize) -> Result<()> {
        let root = self.block(first)?;
        let levels = root[30];
        let deep = self.disk.incompat() & LARGE_FOLDERS != 0;
        let text = if word(&root, 4) != 12
            || word(&root, 16) != self.disk.size - 12
            || long(&root, 24) != 0
            || root[29] != 8
            || root[31] != 0
        {
            format!("HTREE directory inode {n} has an invalid root node.")
        } else if root[28] > 5 {
            let version = root[28];
            format!("HTREE directory inode {n} has an unsupported hash version ({version})")
        } else if levels > if deep { 2 } else { 1 } {
            format!("HTREE directory inode {n} has a tree depth ({levels}) which is too big")
        } else {
            return Ok(());
        };
        self.stage_inode(n, inode.clone())?;
        self.unindex(n, text)?;
        *inode = self.inode(n)?;
        Ok(())
    }
    /// The blocks of a directory, if they follow each other without a hole.
    pub fn blocks_of(&mut self, n: usize, inode: &[u8]) -> Option<Vec<usize>> {
        let runs = self.runs_of(n, inode)?;
        Some(runs.into_iter().flatten().collect())
    }
    fn runs_of(&mut self, n: usize, inode: &[u8]) -> Option<Vec<Range<usize>>> {
        let (mut runs, mut next) = (Vec::new(), 0);
        for run in self.disk.map(self.f, n, inode).ok()? {
            if let super::super::files::Use::Data(first) = run.place {
                if first != next {
                    return None;
                }
                next += run.count;
                runs.push(run.block..run.block + run.count);
            }
        }
        Some(runs)
    }
    fn index_flaw(&mut self, n: usize, seed: u32, blocks: &[usize]) -> Result<Option<String>> {
        let size = self.disk.size;
        let within = |text: &str| Some(format!("Problem in HTREE directory inode {n}: {text}"));
        let first = blocks.first().ok_or_else(bad)?;
        let root = self.block(*first)?;
        let levels = root[30];
        if word(&root, 16) != size - 12 || root[29] != 8 {
            // That was asked about before.
            return Ok(None);
        }
        let sums = self.disk.has_sums();
        let sound = |b: &[u8], at: usize| {
            !sums || index_sum(b, seed, at).is_some_and(|(sum, tail)| sum == long(b, tail))
        };
        if !sound(&root, 32) {
            return Ok(within("root node fails checksum."));
        }
        // The nodes that are left to read, with the least hash of each.
        let mut nodes = vec![(0, root, 32, levels, 0, 0x1_0000_0000)];
        let mut seen = vec![false; blocks.len()];
        seen[0] = true;
        while let Some((number, b, at, below, least, most)) = nodes.pop() {
            let (limit, count) = (word(&b, at), word(&b, at + 2));
            if limit != (size - at) / 8 - usize::from(sums) {
                return Ok(within(&format!(
                    "block #{number} has invalid limit ({limit})"
                )));
            }
            if !(1..=limit).contains(&count) {
                return Ok(within(&format!(
                    "block #{number} has invalid count ({count})"
                )));
            }
            let mut last = least;
            for i in 0..count {
                let hash = if i == 0 { least } else { long(&b, at + 8 * i) };
                // The lowest bit marks a hash that goes on from the block before.
                if hash & !1 < last & !1 || hash >= most {
                    return Ok(within(&format!(
                        "block #{number} has an unordered hash table"
                    )));
                }
                last = hash;
                let next = long(&b, at + 8 * i + 4) & 0x0fff_ffff;
                if next >= seen.len() {
                    let path = self.path(n);
                    return Ok(Some(format!(
                        "Problem in HTREE directory inode {n} ({path}): bad block number {next}."
                    )));
                }
                if std::mem::replace(&mut seen[next], true) {
                    return Ok(within(&format!("block #{next} referenced twice")));
                }
                if below > 0 {
                    let node = self.block(blocks[next])?;
                    if !is_node(&node) {
                        return Ok(within(&format!("block #{next} is no part of an index")));
                    }
                    if !sound(&node, 8) {
                        return Ok(within("internal node fails checksum."));
                    }
                    let end = if i + 1 < count {
                        long(&b, at + 8 * (i + 1)) + 1
                    } else {
                        most
                    };
                    nodes.push((next, node, 8, below - 1, hash, end));
                }
            }
        }
        Ok(seen
            .iter()
            .position(|&seen| !seen)
            .and_then(|block| within(&format!("block #{block} not referenced"))))
    }
    /// Turn the blocks of an index into blocks of entries. The entries are found
    /// without it, only more slowly.
    pub fn flatten(&mut self, n: usize) -> Result<()> {
        if !self.disk.has_sums() {
            // An index looks like entries that hold nothing.
            return Ok(());
        }
        let size = self.disk.size;
        let inode = self.inode(n)?;
        let seed = self.seed(n, &inode);
        let runs = self.runs_of(n, &inode).unwrap_or_default();
        for (i, at) in runs.into_iter().flatten().enumerate() {
            let mut b = self.block(at)?;
            if i == 0 && word(&b, 4) == 12 && word(&b, 16) == size - 12 {
                put(&mut b, 16, size - 12 - TAIL);
            } else if i > 0 && is_node(&b) {
                put(&mut b, 4, size - TAIL);
            } else {
                continue;
            }
            b[size - TAIL..].fill(0);
            put32(&mut b, size - 8, TAIL_KIND);
            self.stage_page(at, b, seed);
        }
        Ok(())
    }
    fn has_tail(&self, b: &[u8]) -> bool {
        let at = b.len() - TAIL;
        // A block that became part of an index may keep the tail it had before.
        let root = word(b, 4) == 12 && word(b, 16) == at;
        long(b, at) == 0 && long(b, at + 4) == TAIL_KIND && !root && !is_node(b)
    }
    /// Give a block of entries its checksum, and stage it.
    pub fn stage_page(&mut self, at: usize, mut b: Vec<u8>, seed: u32) {
        if self.disk.has_sums() {
            let end = b.len() - TAIL;
            if self.has_tail(&b) {
                let sum = crc32c(seed, &b[..end]) as usize;
                put32(&mut b, end + 8, sum);
            } else {
                let at = if is_node(&b) { 8 } else { 32 };
                if let Some((sum, tail)) = index_sum(&b, seed, at) {
                    put32(&mut b, tail, sum);
                }
            }
        }
        self.stage(at, b);
    }

    fn is_indexed(&self, inode: &[u8]) -> bool {
        long(inode, 32) & 0x1000 != 0 && self.disk.compat() & INDEXES != 0
    }
    fn page(&mut self, n: usize, index: usize, block: usize) -> Result<()> {
        if block == 0 {
            let text = format!("Directory inode {n} has an unallocated block #{index}.");
            let problem = Problem::new(text).verb("Allocate", "ALLOCATED").stop();
            return if index == 0 {
                self.hide(problem)
            } else {
                self.leave(problem)
            };
        }
        let inode = self.inode(n)?;
        let mut b = self.block(block)?;
        let seed = self.seed(n, &inode);
        let mut sound = true;
        let mut end = b.len();
        let mut bare = false;
        if self.disk.has_sums() {
            if self.has_tail(&b) {
                end -= TAIL;
                sound = crc32c(seed, &b[..end]) as usize == long(&b, end + 8);
            } else if !(self.is_indexed(&inode) && (index == 0 || is_node(&b))) {
                bare = true;
            }
        }
        // Everything must be an entry before any of them counts.
        let (mut at, mut whole) = (0, true);
        while at < end {
            let next = entry(&b[..end], at).map(|(_, length, _)| at + length);
            let Some(next) = next else {
                whole = false;
                break;
            };
            at = next;
        }
        if !whole {
            let text =
                format!("Directory inode {n}, block #{index}, offset {at}: directory corrupted");
            self.hide(Problem::new(text).line().salvage().stop())?;
            if self.looks() {
                return Err(Error::other(Halt::Aborted));
            }
            return Ok(());
        }
        if bare {
            let text = format!(
                "Directory inode {n}, block #{index}, offset 0: directory has no checksum."
            );
            self.hide(Problem::new(text).line().stop())?;
        }
        let mut changed = false;
        // The first entry is the directory, and the second the one above it.
        let second = entry(&b[..end], 0).map_or(0, |(_, length, _)| length);
        let mut at = 0;
        while at < end {
            let (_, length, _) = entry(&b[..end], at).ok_or_else(bad)?;
            let place = match (index, at) {
                (0, 0) => Place::Own,
                (0, at) if at == second => Place::Up,
                _ => Place::Other,
            };
            changed |= self.entry(n, &mut b, at, place)?;
            at += length;
        }
        if index == 0 {
            for (at, name) in [(0, &b"."[..]), (second, b"..")] {
                let there = entry(&b[..end], at)
                    .is_some_and(|(_, _, len)| b[at + 8..at + 8 + len] == *name);
                if !there {
                    let name = String::from_utf8_lossy(name);
                    let text = format!("Missing '{name}' in directory inode {n}.");
                    self.hide(Problem::new(text).line().stop())?;
                }
            }
        }
        self.compare_names(n, &b[..end])?;
        if !sound && !changed {
            let text = format!(
                "Directory inode {n}, block #{index}: directory passes checks but fails checksum."
            );
            changed = self.ask(Problem::new(text).line())?;
        }
        if !sound && !self.looks() {
            self.unsure.insert(n);
        }
        if changed {
            self.stage_page(block, b, seed);
        }
        Ok(())
    }
    /// Check one entry. The answer says whether it was changed.
    fn entry(&mut self, dir: usize, b: &mut [u8], at: usize, place: Place) -> Result<bool> {
        let mut n = long(b, at);
        let name = b[at + 8..at + 8 + usize::from(b[at + 6])].to_vec();
        let own = place == Place::Own && name == b".";
        let up = place == Place::Up && name == b"..";
        let mut changed = false;
        if own && n != dir {
            let text = format!("Invalid inode number for '.' in directory inode {dir}.");
            let problem = Problem::new(text).line().stop();
            if dir == 2 {
                // Another directory lies where the root should.
                self.give_up(problem)?;
            } else if self.ask(problem)? {
                put32(b, at, dir);
                n = dir;
                changed = true;
            }
        }
        // The original ends these two names in a zero.
        if let Some(end) = b.get_mut(at + 8 + name.len()).filter(|_| own || up) {
            if *end != 0 {
                let text = format!(
                    "'{}' directory entry in directory inode {dir} is not NULL terminated",
                    String::from_utf8_lossy(&name)
                );
                if self.ask(Problem::new(text).line().stop())? {
                    *end = 0;
                    changed = true;
                }
            }
        }
        if n == 0 {
            return Ok(changed);
        }
        let named = Named { dir, name: &name };
        if !own && !up && matches!(&name[..], b"." | b"..") {
            // What it stands for is an inode without a name, if it is one at all.
            let what = format!("is duplicate '{}' entry.", String::from_utf8_lossy(&name));
            let text = self.about(&named, &what);
            if self.ask(Problem::new(text).line().stop())? {
                put32(b, at, 0);
                return Ok(true);
            }
            return Ok(changed);
        }
        let special = n < self.first_inode() && n != 2 || self.orphan_file() == Some(n);
        if n > self.inodes() || special {
            let text = self.about(&named, &format!("has invalid inode #: {n}."));
            let gone = self.ask(Problem::new(text).line().clear().stop())?;
            if gone {
                put32(b, at, 0);
            }
            return Ok(changed || gone);
        }
        self.reached(&named, n)?;
        let (mut state, mut sure) = (self.nodes.state(n), true);
        if state & USED == 0 {
            let text = self.about(&named, &format!("has deleted/unused inode {n}."));
            if self.ask(Problem::new(text).clear())? {
                put32(b, at, 0);
                return Ok(true);
            }
            if let Some(i) = self.folder(dir).filter(|_| up) {
                self.folders[i].above = n;
            }
            state = kind(&self.inode(n)?);
        } else if state & ODD != 0 {
            let (kept, good) = self.odd(&named, n)?;
            if !good {
                state &= !KIND;
                sure = false;
            }
            if kept {
                self.nodes.set(n, state & !ODD);
            }
        }
        if name.is_empty() || name.iter().any(|c| matches!(c, 0 | b'/')) {
            let text = self.about(&named, "has illegal characters in its name.");
            self.leave(Problem::new(text).line().stop())?;
        }
        if sure || self.looks() {
            changed |= self.filetype(&named, b, at, state & KIND, own || up)?;
        }
        if state & USED == 0 {
            return Ok(changed);
        }
        if up {
            if let Some(i) = self.folder(dir) {
                self.folders[i].above = n;
            }
        } else if !own {
            if let Some(i) = self.folder(n) {
                if self.folders[i].parent != 0 {
                    let path = self.path_down(n);
                    let text = self.about(&named, &format!("is a link to directory {path} ({n})."));
                    self.leave(Problem::new(text).line().clear().stop())?;
                    return Ok(changed);
                }
                self.folders[i].parent = dir;
            }
            if dir == 2 && name == b"lost+found" && state & KIND == 2 {
                self.lost = Some(n);
            }
        }
        self.nodes.link(n);
        Ok(changed)
    }
    fn about(&mut self, entry: &Named, what: &str) -> String {
        let path = self.path(entry.dir);
        format!(
            "Entry '{}' in {path} ({}) {what}",
            visible(entry.name),
            entry.dir
        )
    }
    /// An entry shows that an inode is in use which its group says was never
    /// used. Then the group has to be read as a whole, and the check begins again.
    fn reached(&mut self, entry: &Named, n: usize) -> Result<()> {
        let (g, i) = ((n - 1) / self.disk.ipg, (n - 1) % self.disk.ipg);
        let group = self.group(g);
        let what = if group.says(INODES_UNUSED) {
            format!("in group {g} where _INODE_UNINIT is set.")
        } else if group.expected == Some(group.sum) && i + group.unused >= self.disk.ipg {
            format!("found in group {g}'s unused inodes area.")
        } else {
            return Ok(());
        };
        let text = self.about(entry, &format!("references inode {n} {what}"));
        if self.ask(Problem::new(text).line().quiet())? {
            self.describe(g, |d| {
                d.clear(INODES_UNUSED);
                d.unused(0);
            });
            return Err(Error::other(Halt::Restart));
        }
        Ok(())
    }
    fn filetype(
        &mut self,
        named: &Named,
        b: &mut [u8],
        at: usize,
        kind: u8,
        dots: bool,
    ) -> Result<bool> {
        let was = b[at + 7];
        if self.disk.incompat() & FILETYPE == 0 || was == kind {
            return Ok(false);
        }
        if was == 0 {
            let path = self.path(named.dir);
            let text = format!(
                "Setting filetype for entry '{}' in {path} ({}) to {kind}.",
                visible(named.name),
                named.dir
            );
            let made = self.note(&text)?;
            if made {
                b[at + 7] = kind;
            }
            return Ok(made);
        }
        let text = self.about(
            named,
            &format!("has an incorrect filetype (was {was}, should be {kind})."),
        );
        let problem = Problem::new(text).line().stop();
        // One wrong bit turns a directory into a file, and all it holds would be
        // lost with it.
        if kind != 0 && (was == 2) != (kind == 2) && !(dots && kind == 2) && !self.looks() {
            self.hide(problem)?;
            return Ok(false);
        }
        let yes = self.ask(problem)?;
        if yes {
            b[at + 7] = kind;
        }
        Ok(yes)
    }
    /// Look again at an inode with fields that cannot be true, now that it has a
    /// name to tell of. The answer says whether all of them were dealt with, and
    /// whether the inode can be what its type says.
    fn odd(&mut self, entry: &Named, n: usize) -> Result<(bool, bool)> {
        let inode = self.inode(n)?;
        let path = match entry.name {
            b"." => self.path(entry.dir),
            b".." => format!("{}/..", self.path(entry.dir)),
            _ => self.path_of(entry.dir, n),
        };
        let state = self.nodes.state(n);
        let what = match state & KIND {
            0 => Some(format!(
                "Inode {n} ({path}) has invalid mode (0{:o}).",
                mode(&inode)
            )),
            3 => Some(format!(
                "Inode {n} ({path}) is an illegal character device."
            )),
            4 => Some(format!("Inode {n} ({path}) is an illegal block device.")),
            5 => Some(format!("Inode {n} ({path}) is an illegal FIFO.")),
            6 => Some(format!("Inode {n} ({path}) is an illegal socket.")),
            7 => Some(format!("Symlink {path} (inode #{n}) is invalid.")),
            _ => None,
        };
        let extents = has_extents(&inode);
        let strays = self.strays(&inode);
        let mut dealt = true;
        let other = strays.iter().any(|stray| stray.is_some()) || self.stray_attributes(&inode);
        // The state does not say what is odd.
        let odd = match state & KIND {
            3..=6 => extents,
            7 => !other,
            _ => true,
        };
        if let Some(text) = what.filter(|_| odd) {
            self.leave(Problem::new(text).line().clear().stop())?;
            return Ok((!self.looks(), false));
        }
        for (name, at, value, stops) in strays.into_iter().flatten() {
            let text = format!("{name} for inode {n} ({path}) is {value}, should be zero.");
            let problem = Problem::new(text).line().clear();
            if self.ask(if stops { problem.stop() } else { problem })? {
                self.edit_inode(n, |inode| match at {
                    112 | 108 => put32(inode, at, 0),
                    _ => put(inode, at, 0),
                })?;
            } else {
                dealt = false;
            }
        }
        if self.stray_attributes(&inode) {
            let at = attribute_block(&inode);
            let text =
                format!("Extended attribute block for inode {n} ({path}) is invalid ({at}).");
            if self.ask(Problem::new(text).line().clear().stop())? {
                self.edit_inode(n, |inode| {
                    put32(inode, 104, 0);
                    put(inode, 118, 0);
                })?;
            } else {
                dealt = false;
            }
        }
        Ok((dealt, true))
    }
    /// The fields of an inode that only have a meaning with some feature that is
    /// missing, or none at all: their names, places, and values, and whether a
    /// check without questions stops there.
    pub fn strays(&self, inode: &[u8]) -> [Option<(&'static str, usize, usize, bool)>; 4] {
        let (restrict, incompat) = (self.disk.restrict(), self.disk.incompat());
        let folder = mode(inode) >> 12 == 4 && incompat & LARGE_FOLDERS == 0;
        [
            (true, "i_faddr", 112, long(inode, 112), true),
            (
                restrict & HUGE_FILE == 0,
                "i_blocks_hi",
                0x74,
                word(inode, 0x74),
                true,
            ),
            (
                incompat & WIDE == 0,
                "i_file_acl_hi",
                0x76,
                word(inode, 0x76),
                false,
            ),
            (folder, "i_size_high", 108, long(inode, 108), false),
        ]
        .map(|(counts, name, at, value, stops)| {
            (counts && value != 0).then_some((name, at, value, stops))
        })
    }
    /// Whether an inode names a block of attributes that the volume cannot have.
    fn stray_attributes(&self, inode: &[u8]) -> bool {
        let at = if self.disk.incompat() & WIDE == 0 {
            long(inode, 104)
        } else {
            attribute_block(inode)
        };
        at != 0 && !(self.disk.first.max(1)..self.disk.blocks).contains(&at)
    }
}

#[test]
fn entries_fill_a_block() {
    let mut b = vec![0; 1024];
    put32(&mut b, 0, 12);
    put(&mut b, 4, 1024);
    b[6] = 4;
    assert_eq!(entry(&b, 0), Some((12, 1024, 4)));
    assert!(!is_node(&b));
    for (at, value) in [(4, 1028), (4, 1022), (4, 8)] {
        let mut b = b.clone();
        put(&mut b, at, value);
        assert_eq!(entry(&b, 0), None, "{value}");
    }
    assert_eq!(entry(&b, 1020), None);
}
