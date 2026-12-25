//! htree_dump: the index of a directory, by "Hash Tree Directories" in the
//! kernel.org ext4 documentation. That does not say how the hash of a name comes
//! about, so that only the hashes in the index are shown.
use super::*;

/// The flag of a directory that has an index.
const INDEXED: usize = 0x1000;

struct Index<'a> {
    d: &'a Disk,
    /// Where each block of the directory lies.
    blocks: Vec<usize>,
    /// Those that were shown.
    seen: Vec<bool>,
}
impl Index<'_> {
    /// Where a block lies that nothing led to before.
    fn place(&mut self, n: usize) -> Result<usize> {
        let place = self.blocks.get(n).copied().ok_or_else(bad)?;
        if std::mem::replace(&mut self.seen[n], true) {
            return refuse(format!("the index leads to block {n} twice"));
        }
        Ok(place)
    }
    /// Show a block of the index, whose room and count are at `at`, and all below it.
    fn node(
        &mut self,
        f: &mut File,
        block: &[u8],
        at: usize,
        levels: usize,
        out: &mut impl Write,
    ) -> Result<()> {
        let (room, count) = (word(block, at), word(block, at + 2));
        writeln!(
            out,
            "Number of entries (count): {count}\nNumber of entries (limit): {room}"
        )?;
        let end = at + 8 * room;
        if count > room || end > block.len() {
            return refuse("the block of the index is damaged");
        }
        if self.d.has_sums() && end + 8 <= block.len() {
            writeln!(out, "Checksum: 0x{:08x}", long(block, end + 4))?;
        }
        let entries: Vec<_> = (0..count)
            .map(|i| {
                // The first hash is where the room and the count are.
                let hash = if i == 0 { 0 } else { long(block, at + 8 * i) };
                (hash, long(block, at + 8 * i + 4) & 0xfff_ffff)
            })
            .collect();
        for (i, (hash, next)) in entries.iter().enumerate() {
            writeln!(out, "Entry #{i}: Hash 0x{hash:08x}, block {next}")?;
        }
        writeln!(out)?;
        for (i, (hash, next)) in entries.iter().enumerate() {
            writeln!(out, "Entry #{i}: Hash 0x{hash:08x}, block {next}")?;
            let place = self.place(*next)?;
            let below = self.d.block(f, place)?;
            if levels > 0 {
                self.node(f, &below, 8, levels - 1, out)?;
            } else {
                writeln!(out, "Reading directory block {next}, phys {place}")?;
                self.names(&below, out)?;
            }
        }
        writeln!(out, "---------------------")
    }
    fn names(&self, block: &[u8], out: &mut impl Write) -> Result<()> {
        let mut entries = Vec::new();
        let read = self.d.listed(block, false, &mut entries);
        let mut column = 0;
        for e in entries {
            let mut text = match e.sum {
                Some(sum) => format!("leaf block checksum: 0x{sum:08x}").into_bytes(),
                None if e.inode == 0 => continue,
                None => {
                    let mut text = format!("{} ({}) ", e.inode, e.length).into_bytes();
                    text.extend_from_slice(&displayed(&e.name));
                    text.push(b' ');
                    text
                }
            };
            text.extend_from_slice(b"  ");
            if column > 0 && column + text.len() > 80 {
                writeln!(out)?;
                column = 0;
            }
            column += text.len();
            out.write_all(&text)?;
        }
        writeln!(out)?;
        read
    }
}
impl Session {
    pub(super) fn dump_index(
        &self,
        d: &Disk,
        f: &mut File,
        path: &[u8],
        out: &mut impl Write,
    ) -> Result<()> {
        let n = d.resolve(f, self.cwd, path)?;
        let inode = d.load_inode(f, n)?;
        if !is_directory(&inode) {
            return refuse("Not a directory");
        }
        if long(&inode, 32) & INDEXED == 0 {
            return refuse("Not a hash-indexed directory");
        }
        let mut blocks = Vec::new();
        for run in d.map(f, n, &inode)? {
            if let Use::Data(_) = run.place {
                blocks.extend(run.block..run.block + run.count);
            }
        }
        let seen = vec![false; blocks.len()];
        let mut index = Index { d, blocks, seen };
        let root = d.block(f, index.place(0)?)?;
        let levels = usize::from(root[30]);
        writeln!(
            out,
            "Root node dump:\n\t Reserved zero: {}\n\t Hash Version: {}\n\t Info length: {}\n\t Indirect levels: {levels}\n\t Flags: {}",
            long(&root, 24),
            root[28],
            root[29],
            root[31]
        )?;
        // No index is deeper than that.
        if levels > 3 {
            return refuse("the root of the index is damaged");
        }
        index.node(f, &root, 24 + usize::from(root[29]), levels, out)
    }
}
