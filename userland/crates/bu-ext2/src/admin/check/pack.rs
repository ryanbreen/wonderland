//! Directories without the room that deleted names left, and files with trees of
//! extents in the place of blocks of pointers. Both are written to free blocks,
//! so that the old ones are whole until the inode leads to the new ones.
use super::super::files::{has_extents, is_inline};
use super::super::layout::*;
use super::super::*;
use super::folders::{entry, TAIL, TAIL_KIND};
use super::inodes::EXTENT_MAP;
use super::maps::{KIND, USED};
use super::mend::Part;
use super::volume::Volume;
use crate::hash;

/// The flag of an inode that a directory has an index.
const INDEX: usize = 0x1000;
/// Where the pairs of an index begin, in its root and in a block below it.
const ROOT: usize = 32;
const NODE: usize = 8;

/// An entry with its name, and without room behind it.
struct Name {
    n: usize,
    kind: u8,
    name: Vec<u8>,
}
impl Name {
    fn len(&self) -> usize {
        (8 + self.name.len()).next_multiple_of(4)
    }
}
/// A block of an indexed directory: the least hash in it, and its names.
struct Leaf {
    hash: usize,
    names: Vec<Name>,
}
fn length(names: &[Name]) -> usize {
    names.iter().map(Name::len).sum()
}
/// The names in a block of entries. An entry of no inode is none.
fn names(b: &[u8]) -> Vec<Name> {
    let (mut names, mut at) = (Vec::new(), 0);
    while let Some((n, length, len)) = entry(b, at) {
        if n != 0 {
            names.push(Name {
                n,
                kind: b[at + 7],
                name: b[at + 8..at + 8 + len].to_vec(),
            });
        }
        at += length;
    }
    names
}
/// Fill a block with entries. The last one takes the room that is left.
fn page(names: &[Name], size: usize, sums: bool) -> Vec<u8> {
    let mut b = vec![0; size];
    let end = if sums { size - TAIL } else { size };
    if sums {
        put32(&mut b, end + 4, TAIL_KIND);
    }
    let mut at = 0;
    for (i, name) in names.iter().enumerate() {
        let length = if i + 1 == names.len() {
            end - at
        } else {
            name.len()
        };
        put32(&mut b, at, name.n);
        put(&mut b, at + 4, length & 0xffff);
        b[at + 6] = name.name.len() as u8;
        b[at + 7] = name.kind;
        b[at + 8..at + 8 + name.name.len()].copy_from_slice(&name.name);
        at += length;
    }
    if names.is_empty() {
        put(&mut b, 4, end & 0xffff);
    }
    b
}
/// Lay entries into as few blocks as they need in this order.
fn pages(names: &[Name], size: usize, sums: bool) -> Vec<Vec<u8>> {
    let end = if sums { size - TAIL } else { size };
    let (mut pages, mut from, mut used) = (Vec::new(), 0, 0);
    for (i, name) in names.iter().enumerate() {
        if used + name.len() > end {
            pages.push(page(&names[from..i], size, sums));
            (from, used) = (i, 0);
        }
        used += name.len();
    }
    pages.push(page(&names[from..], size, sums));
    pages
}
/// Write the pairs of a hash and a block into a block of an index. The first
/// hash has no room, and needs none.
fn pairs(b: &mut [u8], at: usize, limit: usize, pairs: &[(usize, usize)]) {
    b[at..].fill(0);
    for (i, (hash, block)) in pairs.iter().enumerate() {
        put32(b, at + 8 * i, *hash);
        put32(b, at + 8 * i + 4, *block);
    }
    put(b, at, limit);
    put(b, at + 2, pairs.len());
}

impl Volume<'_> {
    /// The directories that get an index without being asked for: those whose own one was taken
    /// away, and long ones that never had one, or lost it to a system that does not keep it.
    pub fn without_index(&mut self) -> Result<Vec<usize>> {
        let mut found = Vec::new();
        if self.disk.compat() & INDEXES == 0 || self.looks() {
            return Ok(found);
        }
        for i in 0..self.folders.len() {
            let n = self.folders[i].node;
            let inode = self.inode(n)?;
            let blocks = super::super::files::length(&inode) / self.disk.size;
            let due = blocks > 2 || self.rebuild.contains(&n);
            if due
                && self.lost != Some(n)
                && !self.is_indexed(&inode)
                && self.is_hashable(n, &inode)?
            {
                found.push(n);
            }
        }
        Ok(found)
    }
    /// Whether the hashes of all names in a directory are known.
    fn is_hashable(&mut self, n: usize, inode: &[u8]) -> Result<bool> {
        let flags = long(inode, 32);
        if flags & FOLDS_CASE == 0 {
            return Ok(true);
        }
        if flags & ENCRYPTED != 0 {
            return Ok(false);
        }
        for at in self.blocks_of(n, inode).unwrap_or_default() {
            let b = self.block(at)?;
            if names(&b).iter().any(|name| !name.name.is_ascii()) {
                return Ok(false);
            }
        }
        Ok(true)
    }
    /// Make every directory as short as its names allow.
    pub fn pack_folders(&mut self) -> Result<()> {
        for i in 0..self.folders.len() {
            let n = self.folders[i].node;
            // The room in /lost+found is there for a purpose.
            if self.lost != Some(n) {
                self.tell_apart(n)?;
                self.pack_folder(n)?;
            }
        }
        Ok(())
    }
    pub fn pack_folder(&mut self, n: usize) -> Result<()> {
        let inode = self.inode(n)?;
        if long(&inode, 32) & FOLDS_CASE != 0 && long(&inode, 32) & ENCRYPTED != 0 {
            // Each entry has a hash behind its name.
            return Ok(());
        }
        if is_inline(&inode) {
            return Ok(());
        }
        let Some(blocks) = self.blocks_of(n, &inode).filter(|b| !b.is_empty()) else {
            return Ok(());
        };
        let kind = match self.disk.sb[0xfc] {
            hash::TEA => hash::TEA,
            _ => hash::HALF_MD4,
        };
        let kind = self.hash_kind(&inode, kind);
        let able = self.disk.compat() & INDEXES != 0 && self.is_hashable(n, &inode)?;
        let folds = long(&inode, 32) & FOLDS_CASE != 0;
        let packed = match kind.filter(|_| able) {
            Some(kind) => self.hashed((kind, folds), &blocks)?,
            // Names that may have changed do not go into an index that cannot be made anew.
            _ if self.unsure.contains(&n) => None,
            _ if self.is_indexed(&inode) => self.packed_index(n, &inode, &blocks)?,
            _ => self.packed_list(&blocks)?,
        };
        let Some((pages, indexed)) = packed else {
            return Ok(());
        };
        let seed = self.seed(n, &inode);
        if pages.len() == 1 && blocks.len() == 1 && !self.is_indexed(&inode) {
            self.stage_page(blocks[0], pages.concat(), seed)?;
            self.tally.modified = true;
            return Ok(());
        }
        // Up to four blocks can lead to the new ones for every one of pointers.
        if self.spare_room() < self.needed(pages.len(), pages.len() / (self.disk.size / 4) + 5) {
            return Ok(());
        }
        let (data, pool): (Vec<_>, Vec<_>) = self
            .lead(n, &inode)?
            .into_iter()
            .partition(|part| part.first.is_some());
        for part in &data {
            self.spared.claim(part.block, part.count, |_| {});
        }
        self.near = self.disk.span((n - 1) / self.disk.ipg).start;
        let (mut new, count) = (Vec::new(), pages.len());
        let mut pages = pages.into_iter();
        let mut first = 0;
        while first < count {
            let found = if has_extents(&inode) {
                self.fresh(count - first)?
            } else {
                self.fresh_low(count - first)?
            };
            new.push(Part {
                first: Some(first),
                block: found.start,
                count: found.len(),
                unwritten: false,
                leads: None,
            });
            first += found.len();
            for (at, page) in found.zip(&mut pages) {
                self.stage_page(at, page, seed)?;
            }
        }
        for left in self.remake(n, &new, pool, true)? {
            self.release(left)?;
        }
        for at in data.iter().flat_map(|p| p.block..p.block + p.count) {
            self.disk.staged.remove(&at);
            self.release(at)?;
        }
        let size = count * self.disk.size;
        self.edit_inode(n, |inode| {
            put32(inode, 4, size & 0xffff_ffff);
            put32(inode, 108, size >> 32);
            let flags = long(inode, 32) & !INDEX;
            put32(inode, 32, flags | if indexed { INDEX } else { 0 });
        })?;
        self.tally.modified = true;
        Ok(())
    }
    /// A directory with a new index, or without one where a single block has room for all names.
    /// Nothing means that it is like that, or cannot be read.
    fn hashed(
        &mut self,
        (kind, folds): (u8, bool),
        blocks: &[usize],
    ) -> Result<Option<(Vec<Vec<u8>>, bool)>> {
        let (size, sums) = (self.disk.size, self.disk.has_sums());
        let end = if sums { size - TAIL } else { size };
        let (mut before, mut all) = (Vec::new(), Vec::new());
        for &at in blocks {
            let b = self.block(at)?;
            all.extend(names(&b));
            before.push(b);
        }
        let dotted = |all: &[Name]| all.len() > 1 && all[0].name == b"." && all[1].name == b"..";
        if !dotted(&all) {
            return Ok(None);
        }
        let mut rest = all.split_off(2);
        // All but the sums, which are made when a block is staged.
        let same = |new: &[Vec<u8>], till: usize| {
            new.len() == before.len()
                && new.iter().zip(&before).all(|(a, b)| a[..till] == b[..till])
        };
        if length(&all) + length(&rest) <= end {
            all.append(&mut rest);
            all[2..].sort_by_key(|name| name.n);
            let new = pages(&all, size, sums);
            return Ok((!same(&new, end)).then_some((new, false)));
        }
        let mut hashed = Vec::with_capacity(rest.len());
        for name in rest {
            hashed.push((self.hash_of(kind, &name.name, folds).ok_or_else(bad)?, name));
        }
        hashed.sort_by(|(a, x), (b, y)| (a, &x.name).cmp(&(b, &y.name)));
        // A fifth of each block stays free for new names. A hash that goes on in the next block
        // is odd there.
        let (mut leaves, mut left, mut last) = (Vec::<Leaf>::new(), 0, None);
        for ((major, _), name) in hashed {
            let need = name.len();
            if leaves.is_empty() || left < size / 5 || left < need {
                let more = usize::from(last == Some(major));
                leaves.push(Leaf {
                    hash: major as usize | more,
                    names: Vec::new(),
                });
                left = end;
            }
            left -= need;
            last = Some(major);
            if let Some(leaf) = leaves.last_mut() {
                leaf.names.push(name);
            }
        }
        let room = |at: usize| (size - at) / 8 - usize::from(sums);
        let mut list: Vec<_> = leaves
            .iter()
            .enumerate()
            .map(|(i, leaf)| (leaf.hash, 1 + i))
            .collect();
        list[0].0 = 0;
        let mut new = vec![vec![0; size]];
        new.extend(leaves.iter().map(|leaf| page(&leaf.names, size, sums)));
        let mut levels = 0;
        while list.len() > room(ROOT) {
            levels += 1;
            let mut above = Vec::new();
            for part in list.chunks(room(NODE)) {
                above.push((part[0].0, new.len()));
                let mut b = vec![0; size];
                put(&mut b, 4, size & 0xffff);
                pairs(&mut b, NODE, room(NODE), part);
                new.push(b);
            }
            list = above;
        }
        if levels
            > if self.disk.incompat() & LARGE_FOLDERS != 0 {
                2
            } else {
                1
            }
        {
            return self.packed_list(blocks);
        }
        let root = &mut new[0];
        let typed = self.disk.incompat() & FILETYPE != 0;
        for (at, room, name) in [(0, 12, &all[0]), (12, size - 12, &all[1])] {
            put32(root, at, name.n);
            put(root, at + 4, room & 0xffff);
            root[at + 6] = name.name.len() as u8;
            root[at + 7] = if typed { 2 } else { 0 };
            root[at + 8..at + 8 + name.name.len()].copy_from_slice(&name.name);
        }
        // Where bytes are taken for positive numbers, the superblock says it.
        root[28] = if kind >= hash::UNSIGNED {
            kind - hash::UNSIGNED
        } else {
            kind
        };
        root[29] = 8;
        root[30] = levels;
        pairs(root, ROOT, room(ROOT), &list);
        Ok((!same(&new, size - TAIL)).then_some((new, true)))
    }
    /// A directory without an index, with its names in the order of their inodes,
    /// so that whoever asks about each file reads the inodes in one go. Nothing
    /// means that it is like that.
    fn packed_list(&mut self, blocks: &[usize]) -> Result<Option<(Vec<Vec<u8>>, bool)>> {
        let mut all = Vec::new();
        let mut before = Vec::new();
        for &at in blocks {
            before.push(self.block(at)?);
            all.extend(names(&before[before.len() - 1]));
        }
        // The first two are the directory itself and the one above it.
        if all.len() < 2 || all[0].name != b"." || all[1].name != b".." {
            return Ok(None);
        }
        all[2..].sort_by_key(|name| name.n);
        let pages = pages(&all, self.disk.size, self.disk.has_sums());
        let end = self.disk.size - if self.disk.has_sums() { TAIL } else { 0 };
        let same = pages.len() == before.len()
            && pages.iter().zip(&before).all(|(a, b)| a[..end] == b[..end]);
        Ok((!same).then_some((pages, false)))
    }
    /// An indexed directory, with neighbors in the order of the hashes in one block
    /// where they fit, so that no hash has to be known. A fifth of each block stays
    /// free for new names. Nothing means that no block is saved, or that the index
    /// is damaged and stays so.
    fn packed_index(
        &mut self,
        n: usize,
        inode: &[u8],
        blocks: &[usize],
    ) -> Result<Option<(Vec<Vec<u8>>, bool)>> {
        let (size, sums) = (self.disk.size, self.disk.has_sums());
        let seed = self.seed(n, inode);
        let root = self.block(blocks[0])?;
        if self.root_flaw(n, &root).is_some() || self.index_flaw(n, seed, blocks)?.is_some() {
            return Ok(None);
        }
        let mut leaves: Vec<Leaf> = Vec::new();
        // The blocks that are left to read, the next one last.
        let mut open = vec![(0, 0, root[30] as usize + 1)];
        let most = (size - TAIL) * 4 / 5;
        while let Some((hash, block, below)) = open.pop() {
            let b = self.block(blocks[block])?;
            if below > 0 {
                let at = if block == 0 { ROOT } else { NODE };
                for i in (0..word(&b, at + 2)).rev() {
                    let own = if i == 0 { hash } else { long(&b, at + 8 * i) };
                    let next = long(&b, at + 8 * i + 4) & 0x0fff_ffff;
                    open.push((own, next, below - 1));
                }
                continue;
            }
            let more = names(&b);
            match leaves.last_mut() {
                Some(last) if length(&last.names) + length(&more) <= most => {
                    last.names.extend(more)
                }
                _ => leaves.push(Leaf { hash, names: more }),
            }
        }
        let mut dots = names(&root);
        dots.truncate(2);
        let count: usize = leaves.iter().map(|leaf| length(&leaf.names)).sum();
        let end = if sums { size - TAIL } else { size };
        if length(&dots) + count <= end {
            // One block needs no index.
            dots.extend(leaves.into_iter().flat_map(|leaf| leaf.names));
            dots[2..].sort_by_key(|name| name.n);
            return Ok(Some((pages(&dots, size, sums), false)));
        }
        let room = |at: usize| (size - at) / 8 - usize::from(sums);
        let nodes = match leaves.len() {
            count if count <= room(ROOT) => 0,
            count => count.div_ceil(room(NODE)),
        };
        if nodes > room(ROOT) || 1 + nodes + leaves.len() >= blocks.len() {
            return Ok(None);
        }
        let list: Vec<_> = leaves
            .iter()
            .enumerate()
            .map(|(i, leaf)| (leaf.hash, 1 + nodes + i))
            .collect();
        let mut head = root.clone();
        head[30] = u8::from(nodes > 0);
        let mut made = Vec::new();
        if nodes == 0 {
            pairs(&mut head, ROOT, room(ROOT), &list);
        } else {
            let mut top = Vec::new();
            for (i, part) in list.chunks(room(NODE)).enumerate() {
                top.push((part[0].0, 1 + i));
                let mut b = vec![0; size];
                put(&mut b, 4, size & 0xffff);
                pairs(&mut b, NODE, room(NODE), part);
                made.push(b);
            }
            pairs(&mut head, ROOT, room(ROOT), &top);
        }
        let mut all = vec![head];
        all.append(&mut made);
        all.extend(leaves.iter().map(|leaf| page(&leaf.names, size, sums)));
        Ok(Some((all, true)))
    }

    /// Give the files with blocks of pointers trees of extents.
    pub fn convert_files(&mut self) -> Result<()> {
        for g in 0..self.count() {
            for i in 0..self.nodes.known(g) {
                let n = g * self.disk.ipg + i + 1;
                let state = self.nodes.state(n);
                let usual = n == 2 || n >= self.first_inode();
                if state & USED != 0
                    && matches!(state & KIND, 1 | 2 | 7)
                    && usual
                    && !self.is_kept(n)
                {
                    self.convert_file(n)?;
                }
            }
        }
        Ok(())
    }
    /// The answer says whether it was done.
    pub fn convert_file(&mut self, n: usize) -> Result<bool> {
        let mut inode = self.inode(n)?;
        if has_extents(&inode) || is_inline(&inode) || self.disk.fast_link(&inode).is_some() {
            return Ok(false);
        }
        let (data, mut pool): (Vec<_>, Vec<_>) = self
            .lead(n, &inode)?
            .into_iter()
            .partition(|part| part.first.is_some());
        // Every node of the tree leads to more than eighty others.
        if data.is_empty() || self.spare_room() < self.needed(0, data.len() / 40 + 5) {
            return Ok(false);
        }
        // The old inode leads to these until the new one is written.
        pool.iter_mut().for_each(|part| part.leads = None);
        let flags = long(&inode, 32) | EXTENT_MAP;
        put32(&mut inode, 32, flags);
        inode[40..100].fill(0);
        self.stage_inode(n, inode)?;
        self.near = self.disk.span((n - 1) / self.disk.ipg).start;
        for left in self.remake(n, &data, pool, true)? {
            self.release(left)?;
        }
        let features = self.disk.incompat() | EXTENTS;
        put32(&mut self.disk.sb, 96, features);
        self.tally.modified = true;
        Ok(true)
    }
}

#[test]
fn a_damaged_index_that_stays_costs_no_name() {
    use super::{check, tests, Event, Mode, Request};
    let (mut f, _, kind) = tests::volume("stale-index");
    let root = kind - 7 - 44;
    // The first name after the two dots stands where an index has its depth and how
    // many blocks it leads to, and this one says that there are none.
    let entries = [(2, "."), (2, ".."), (12, "a"), (11, "lost+found")].map(|(n, name)| Name {
        n,
        kind: if n == 12 { 1 } else { 2 },
        name: name.into(),
    });
    write(&mut f, root, &page(&entries, 1024, false)).unwrap();
    let compat = read(&mut f, 1024 + 92, 1).unwrap()[0];
    write(&mut f, 1024 + 92, &[compat | INDEXES as u8]).unwrap();
    let node = long(&read(&mut f, 2048, 32).unwrap(), 8) * 1024 + 128;
    write(&mut f, node + 32, &(INDEX as u32).to_le_bytes()).unwrap();
    let mut asked = 0;
    let request = Request {
        pack: true,
        ..tests::asks(Mode::Ask)
    };
    let report = check(&mut f, request, |_, event| {
        if let Event::Problem(problem) = event {
            asked += usize::from(problem.text.contains("invalid root node"));
        }
        Ok(false)
    });
    assert!(report.unwrap().errors);
    assert_eq!(asked, 1);
    let left: Vec<_> = names(&read(&mut f, root, 1024).unwrap())
        .into_iter()
        .map(|name| name.name)
        .collect();
    assert_eq!(left, entries.map(|name| name.name));
}
