//! The maps of files that get their blocks one after the other, with room between
//! them for the blocks that a map takes. Where those go is as in images that Debian
//! 13's mke2fs made with -d: a new extent is listed as soon as its first block is
//! taken, and a full block of extents gives its last one to the next.
use super::space::Space;
use super::*;

/// The entries that an inode has room for.
const ROOT_ROOM: usize = 4;

struct Node {
    /// The block it lies in, which for the first is the inode.
    at: usize,
    depth: usize,
    /// The first block of the file that it is about, where that lies, and how many of
    /// them follow there.
    entries: Vec<(usize, usize, usize)>,
    /// How many of them count. The original leaves one that moved to the next block.
    count: usize,
}
/// Extents, by the nodes of their tree. The last nodes of all depths are open.
struct Extents {
    nodes: Vec<Node>,
    open: Vec<usize>,
    /// The entries that a block has room for.
    most: usize,
    /// What the inode held before its entries moved to a block. The original leaves
    /// those that are not written over.
    left: [u8; 60],
}
impl Node {
    fn push(&mut self, entry: (usize, usize, usize)) {
        self.entries.push(entry);
        self.count += 1;
    }
    fn write(&self, block: &mut [u8], most: usize) {
        for (i, value) in [0xf30a, self.count, most, self.depth]
            .into_iter()
            .enumerate()
        {
            put(block, i * 2, value);
        }
        for (i, &(logical, at, count)) in self.entries.iter().enumerate() {
            let entry = &mut block[12 + i * 12..24 + i * 12];
            entry.fill(0);
            put32(entry, 0, logical);
            if self.depth == 0 {
                put(entry, 4, count);
                put(entry, 6, at >> 32);
                put32(entry, 8, at);
            } else {
                put32(entry, 4, at);
                put(entry, 8, at >> 32);
            }
        }
    }
}
impl Extents {
    /// Make room in the open node that is so many above the last leaf.
    fn make_room(&mut self, space: &mut Space, up: usize) -> Option<()> {
        let level = self.open.len() - 1 - up;
        let index = self.open[level];
        let room = if level == 0 { ROOT_ROOM } else { self.most };
        if self.nodes[index].count < room {
            return Some(());
        }
        if level > 0 {
            self.make_room(space, up + 1)?;
        }
        let at = space.take_run(0, 1)?.start;
        let node = &mut self.nodes[index];
        if level == 0 {
            node.write(&mut self.left, ROOT_ROOM);
        }
        let depth = node.depth;
        let entries = if level == 0 {
            // All of them move, and the inode leads to where they are.
            node.depth += 1;
            let entries = std::mem::take(&mut node.entries);
            node.count = 0;
            node.push((entries[0].0, at, 0));
            entries
        } else {
            node.count -= 1;
            vec![*node.entries.last()?]
        };
        let first = entries[0].0;
        let new = self.nodes.len();
        let count = entries.len();
        self.nodes.push(Node {
            at,
            depth,
            entries,
            count,
        });
        if level == 0 {
            self.open.insert(1, new);
        } else {
            // The one above is another by now if the tree got deeper.
            let level = self.open.len() - 1 - up;
            self.open[level] = new;
            let above = self.open[level - 1];
            self.nodes[above].push((first, at, 0));
        }
        Some(())
    }
    /// List a block of the file that comes after all others.
    fn push(&mut self, space: &mut Space, logical: usize, at: usize) -> Option<()> {
        let leaf = *self.open.last()?;
        if let Some(last) = self.nodes[leaf].entries.last_mut() {
            let goes_on = last.0 + last.2 == logical && last.1 + last.2 == at;
            if goes_on && last.2 < EXTENT {
                last.2 += 1;
                return Some(());
            }
        }
        self.make_room(space, 0)?;
        let leaf = *self.open.last()?;
        self.nodes[leaf].push((logical, at, 1));
        Some(())
    }
}

/// Numbers of blocks: twelve in the inode, and the others in blocks one, two, and
/// three deep.
struct Numbers {
    body: [u8; 60],
    index: Vec<(usize, Vec<u8>)>,
    /// The block of numbers that is open at each depth: which one it is in the file, and
    /// its place in `index`.
    open: [Option<(usize, usize)>; 3],
}

enum Kind {
    Extents(Extents),
    Numbers(Numbers),
}
/// The map of a file that grows.
pub(super) struct Grown {
    kind: Kind,
    size: usize,
    /// Where the search for a free block begins.
    goal: usize,
    /// How many blocks the file has, without those of the map, and the last one: where it is
    /// in the file, and on the disk.
    blocks: usize,
    last: Option<(usize, usize)>,
    /// Blocks of a cluster. One of them is for a part of one file alone.
    ratio: usize,
}
impl Grown {
    pub fn new(extents: bool, size: usize, goal: usize) -> Self {
        let kind = if extents {
            let root = Node {
                at: 0,
                depth: 0,
                entries: Vec::new(),
                count: 0,
            };
            Kind::Extents(Extents {
                nodes: vec![root],
                open: vec![0],
                most: (size - 12) / 12,
                left: [0; 60],
            })
        } else {
            Kind::Numbers(Numbers {
                body: [0; 60],
                index: Vec::new(),
                open: [None; 3],
            })
        };
        Self {
            kind,
            size,
            goal,
            blocks: 0,
            last: None,
            ratio: 1,
        }
    }
    /// The blocks that a file can have.
    pub fn most(extents: bool, size: usize) -> usize {
        let each = size / 4;
        if extents {
            (1 << 32) - 1
        } else {
            12 + each + each * each + each * each * each
        }
    }
    /// List a block that is in use already.
    pub fn list(&mut self, space: &mut Space, logical: usize, at: usize) -> Option<()> {
        self.note(space, logical, at);
        match &mut self.kind {
            Kind::Extents(extents) => extents.push(space, logical, at),
            Kind::Numbers(numbers) => numbers
                .list((space, self.goal), self.size, logical, Some(at))
                .map(|_| ()),
        }
    }
    /// Take the next free block for one of the file.
    pub fn take(&mut self, space: &mut Space, logical: usize) -> Option<usize> {
        let known = self.within(space, logical);
        let at = match &mut self.kind {
            Kind::Extents(extents) => {
                let at = match known {
                    Some(at) => at,
                    None => space.take_run(self.goal, 1)?.start + logical % space.ratio(),
                };
                extents.push(space, logical, at)?;
                at
            }
            Kind::Numbers(numbers) => numbers.list((space, self.goal), self.size, logical, None)?,
        };
        self.note(space, logical, at);
        Some(at)
    }
    /// Where a block goes that is in the same cluster as the one before it.
    fn within(&self, space: &Space, logical: usize) -> Option<usize> {
        let ratio = space.ratio();
        let (last, at) = self.last?;
        (last / ratio == logical / ratio).then_some(at + logical - last)
    }
    fn note(&mut self, space: &Space, logical: usize, at: usize) {
        self.ratio = space.ratio();
        if self.within(space, logical).is_none() {
            self.blocks += self.ratio;
        }
        self.last = Some((logical, at));
    }
    /// The blocks that the file and its map take.
    pub fn count(&self) -> usize {
        self.blocks
            + match &self.kind {
                Kind::Extents(extents) => (extents.nodes.len() - 1) * self.ratio,
                Kind::Numbers(numbers) => numbers.index.len(),
            }
    }
    /// What the inode holds, and the blocks of the map. The state that their checksums
    /// start from is there when they have some.
    pub fn finish(self, seed: Option<u32>) -> ([u8; 60], Vec<(usize, Vec<u8>)>) {
        let extents = match self.kind {
            Kind::Numbers(numbers) => return (numbers.body, numbers.index),
            Kind::Extents(extents) => extents,
        };
        let mut body = extents.left;
        extents.nodes[0].write(&mut body, ROOT_ROOM);
        let mut blocks = Vec::new();
        for node in &extents.nodes[1..] {
            let mut block = vec![0; self.size];
            node.write(&mut block, extents.most);
            if let Some(seed) = seed {
                let end = 12 + extents.most * 12;
                let sum = crc32c(seed, &block[..end]);
                put32(&mut block, end, sum as usize);
            }
            blocks.push((node.at, block));
        }
        (body, blocks)
    }
}
impl Numbers {
    /// Write the number of a block down, or that of a new one, and give it back. The
    /// blocks of numbers that this needs come before it.
    fn list(
        &mut self,
        (space, goal): (&mut Space, usize),
        size: usize,
        logical: usize,
        at: Option<usize>,
    ) -> Option<usize> {
        let mut new = || space.take_run(goal, 1).map(|run| run.start);
        let each = size / 4;
        if logical < 12 {
            let at = at.or_else(new)?;
            put32(&mut self.body, logical * 4, at);
            return Some(at);
        }
        let mut within = logical - 12;
        let mut depth = 1;
        while within >= each.pow(depth) {
            within -= each.pow(depth);
            depth += 1;
        }
        // The blocks that lead to it, from the top down.
        let mut above: Option<usize> = None;
        for level in (0..depth).rev() {
            // How many blocks of the file one of this level is about.
            let which = logical - within % each.pow(level + 1);
            let level = level as usize;
            let known = self.open[level].filter(|(first, _)| *first == which);
            let place = match known {
                Some((_, place)) => place,
                None => {
                    let at = new()?;
                    let place = self.index.len();
                    self.index.push((at, vec![0; size]));
                    self.open[level] = Some((which, place));
                    match above {
                        None => put32(&mut self.body, (11 + depth as usize) * 4, at),
                        Some(above) => {
                            let slot = within / each.pow(level as u32 + 1) % each;
                            put32(&mut self.index[above].1, slot * 4, at);
                        }
                    }
                    place
                }
            };
            above = Some(place);
        }
        let at = at.or_else(new)?;
        put32(&mut self.index[above?].1, within % each * 4, at);
        Some(at)
    }
}
