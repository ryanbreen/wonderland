//! htree_dump: the index of a directory, by "Hash Tree Directories" in the
//! kernel.org ext4 documentation, and dx_hash: the hash of a name.
use super::*;
use crate::hash;

/// The flag of a directory that has an index.
const INDEXED: usize = 0x1000;

struct Index<'a> {
    d: &'a Disk,
    /// Where each block of the directory lies.
    blocks: Vec<usize>,
    /// Those that were shown.
    seen: Vec<bool>,
    /// By which kind of hash the names are in order.
    kind: u8,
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
                    let sum = hash::hash(self.kind, &seed(self.d), &e.name)
                        .map(|(high, low)| format!("0x{high:08x}-{low:08x} "))
                        .unwrap_or_default();
                    let mut text = format!("{} {sum}({}) ", e.inode, e.length).into_bytes();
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
/// The bytes that every hash of a volume begins with.
fn seed(d: &Disk) -> [u8; 16] {
    d.sb[0xec..0xfc].try_into().expect("16 bytes")
}
/// The kind of a hash, whose number an index has without how bytes above 127 are taken.
fn kind(d: &Disk, said: u8) -> u8 {
    let unsigned = long(&d.sb, 0x160) & 2 != 0 && said < hash::UNSIGNED;
    said + if unsigned { hash::UNSIGNED } else { 0 }
}
impl Session {
    /// The hash of a name, of the kind and with the seed that the options give.
    pub(super) fn hash(
        &self,
        d: &Disk,
        cmd: &str,
        rest: &[&[u8]],
        out: &mut impl Write,
    ) -> Result<()> {
        let (mut kind, mut seed, mut wordy) = (kind(d, d.sb[0xfc]), seed(d), false);
        let mut operands = Vec::new();
        let mut words = rest.iter();
        while let Some(&word) = words.next() {
            let mut letters = match word.strip_prefix(b"-") {
                Some(letters) if !letters.is_empty() => letters,
                _ => {
                    operands.push(word);
                    continue;
                }
            };
            while let Some((&c, more)) = letters.split_first() {
                letters = more;
                if c == b'v' {
                    wordy = true;
                    continue;
                }
                if !matches!(c, b'h' | b's') {
                    if matches!(c, b'c' | b'e') {
                        return refuse("names with capitals folded are not supported");
                    }
                    options(cmd, "", &[&[b'-', c]])?;
                }
                let value = match std::mem::take(&mut letters) {
                    b"" => *words.next().ok_or_else(usage)?,
                    value => value,
                };
                if c == b's' {
                    seed = Uuid::parse(value).map(|id| id.0).ok_or_else(|| {
                        Error::other(Plain(format!("Invalid UUID format: {}", show(value))))
                    })?;
                    continue;
                }
                kind = match value {
                    b"half_md4" => hash::HALF_MD4,
                    b"tea" => hash::TEA,
                    // The other kinds have only numbers.
                    _ => std::str::from_utf8(value).map_or(0, |n| n.parse().unwrap_or(0)),
                };
            }
        }
        let &[name] = operands.as_slice() else {
            return Err(usage());
        };
        let Some((high, low)) = hash::hash(kind, &seed, name) else {
            return refuse("only the hashes half_md4 and tea are supported");
        };
        out.write_all(b"Hash of ")?;
        out.write_all(&displayed(name))?;
        writeln!(out, " is 0x{high:x} (minor 0x{low:x})")?;
        if wordy {
            writeln!(
                out,
                "  using hash algorithm {kind} and hash_seed {}",
                Uuid(seed)
            )?;
        }
        Ok(())
    }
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
        let mut index = Index {
            d,
            blocks,
            seen,
            kind: 0,
        };
        let root = d.block(f, index.place(0)?)?;
        index.kind = kind(d, root[28]);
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
