//! logdump: what the journal holds, by "Journal (jbd2)" in the kernel.org ext4
//! documentation.
use super::super::super::check::{fast, high, put_high};
use super::super::super::check::{Log, COMMIT, DESCRIPTOR, ESCAPED, MAGIC, REVOKE};
use super::super::super::header::kept_for_fast;
use super::*;

/// The feature of a journal whose last blocks are kept for fast commits.
const FAST_COMMITS: usize = 0x20;

/// What to show of a journal.
#[derive(Default)]
struct Wanted {
    /// What the descriptors and the revoke blocks list.
    all: bool,
    contents: bool,
    /// Transactions that are in their places already.
    old: bool,
    /// How many transactions, which goes on past blocks that hold nothing.
    count: Option<usize>,
    /// The copies of one block alone.
    block: Option<usize>,
    /// Which inode, the block that holds it, and its place in that.
    inode: Option<(usize, usize, usize)>,
}
/// Where a journal is.
struct Journal<'a> {
    file: &'a mut File,
    log: Log,
    size: usize,
}
impl Journal<'_> {
    fn block(&mut self, at: usize) -> Result<Vec<u8>> {
        let place = *self.log.places.get(at).ok_or_else(bad)?;
        read(self.file, place * self.size, self.size).map_err(|e| during(&e, "reading journal"))
    }
    /// Show the journal from its start to its end.
    fn show(&mut self, d: &Disk, wanted: &Wanted, out: &mut impl Write) -> Result<()> {
        let head = &self.log.head;
        let (start, mut expected) = (high(head, 28), high(head, 24));
        writeln!(
            out,
            "Journal starts at block {start}, transaction {expected}"
        )?;
        let length = self.log.end.saturating_sub(self.log.first);
        if start == 0 && !wanted.old || length == 0 {
            return Ok(());
        }
        let mut at = if start == 0 { self.log.first } else { start };
        if !(self.log.first..self.log.end).contains(&at) {
            return Err(bad());
        }
        let short = wanted.block.is_none() && wanted.inode.is_none();
        let (mut done, mut count, mut empty) = (0, 0, false);
        while done < length {
            let block = self.block(at)?;
            if high(&block, 0) != MAGIC {
                if !std::mem::replace(&mut empty, true) {
                    writeln!(out, "No magic number at block {at}: end of journal.")?;
                }
                if wanted.count.is_none() || !wanted.old {
                    return Ok(());
                }
                (at, done) = (self.log.after(at, 1), done + 1);
                continue;
            }
            let (kind, number) = (high(&block, 4), high(&block, 8));
            if number != expected {
                writeln!(
                    out,
                    "Found sequence {number} (not {expected}) at block {at}: end of journal."
                )?;
                if !wanted.old {
                    return Ok(());
                }
            }
            let name = match kind {
                DESCRIPTOR => "descriptor block",
                COMMIT => "commit block",
                3 => "V1 superblock",
                4 => "V2 superblock",
                REVOKE => "revoke table",
                _ => "unknown block",
            };
            if short {
                writeln!(
                    out,
                    "Found expected sequence {number}, type {kind} ({name}) at block {at}"
                )?;
            }
            let mut step = 1;
            match kind {
                DESCRIPTOR => step += self.descriptor(d, &block, (at, expected), wanted, out)?,
                REVOKE => self.revoke(&block, (at, expected), wanted, out)?,
                COMMIT => {
                    expected = (expected + 1) & 0xffff_ffff;
                    count += 1;
                    if wanted.old && wanted.count == Some(count) {
                        return Ok(());
                    }
                }
                _ => return refuse(format!("Unexpected block type {kind} at block {at}.")),
            }
            (at, done) = (self.log.after(at, step), done + step);
        }
        if wanted.count.is_some() {
            writeln!(out, "Dump all {count} journal records.")?;
        }
        Ok(())
    }
    /// Show the records of the fast commits, also of those that are done already. They end with
    /// a commit of another transaction than the first record says.
    fn show_fast(&mut self, out: &mut impl Write) -> Result<()> {
        let mut number = None;
        // What is there as 32 bits is shown with a sign.
        let signed = |value: &[u8], at: usize| long(value, at) as u32 as i32;
        for i in 1..kept_for_fast(&self.log.head) {
            let first = high(&self.log.head, 16).saturating_sub(kept_for_fast(&self.log.head));
            if first + i >= self.log.places.len() {
                break;
            }
            let block = self.block(first + i)?;
            for (kind, value) in fast::fields(&block).0 {
                match kind {
                    fast::HEAD => {
                        number = Some(long(value, 4));
                        write!(
                            out,
                            "\n*** Fast Commit Area ***\ntag HEAD, features 0x{:x}, tid {}",
                            long(value, 0),
                            signed(value, 4)
                        )?;
                    }
                    fast::ADD => write!(
                        out,
                        "tag ADD_RANGE, inode {}, lblk {}, pblk {}, len {}",
                        signed(value, 0),
                        signed(value, 4),
                        long(value, 12) | word(value, 10) << 32,
                        match word(value, 8) {
                            count if count > fast::UNWRITTEN => count - fast::UNWRITTEN,
                            count => count,
                        }
                    )?,
                    fast::CUT => write!(
                        out,
                        "tag DEL_RANGE, inode {}, lblk {}, len {}",
                        signed(value, 0),
                        signed(value, 4),
                        signed(value, 8)
                    )?,
                    fast::MAKE | fast::LINK | fast::UNLINK => {
                        let name = match kind {
                            fast::MAKE => "CREAT_DENTRY",
                            fast::LINK => "ADD_ENTRY",
                            _ => "DEL_ENTRY",
                        };
                        let (above, n) = (signed(value, 0), signed(value, 4));
                        write!(out, "tag {name}, parent {above}, ino {n}, name \"")?;
                        out.write_all(&value[8..])?;
                        write!(out, "\"")?;
                    }
                    fast::INODE => write!(out, "tag INODE, inode {}", signed(value, 0))?,
                    fast::PAD => write!(out, "tag PAD")?,
                    _ => write!(out, "tag TAIL, tid {}", signed(value, 0))?,
                }
                writeln!(out)?;
                if kind == fast::END && number.is_some_and(|number| number != long(value, 0)) {
                    return Ok(());
                }
            }
        }
        Ok(())
    }
    /// Show the blocks that follow a descriptor. The answer is how many there are.
    fn descriptor(
        &mut self,
        d: &Disk,
        block: &[u8],
        (at, sequence): (usize, usize),
        wanted: &Wanted,
        out: &mut impl Write,
    ) -> Result<usize> {
        if wanted.all {
            writeln!(
                out,
                "Dumping descriptor block, sequence {sequence}, at block {at}:"
            )?;
        }
        let tags = self.log.tags(block).ok_or_else(bad)?;
        let count = tags.len();
        for (i, (target, flags, _)) in tags.into_iter().enumerate() {
            let place = self.log.after(at, i + 1);
            let found = wanted.block == Some(target);
            if wanted.all {
                writeln!(
                    out,
                    "  FS block {target} logged at journal block {place} (flags 0x{flags:x})"
                )?;
            } else if found {
                writeln!(
                    out,
                    "  FS block {target} logged at sequence {sequence}, journal block {place} (flags 0x{flags:x})"
                )?;
            } else {
                continue;
            }
            let inode = wanted
                .inode
                .filter(|&(_, block, _)| found && block == target);
            if inode.is_none() && !wanted.contents {
                continue;
            }
            let mut data = self.block(place)?;
            if flags & ESCAPED != 0 {
                put_high(&mut data, 0, MAGIC);
            }
            if let Some((n, _, offset)) = inode {
                // A journal of another volume can have smaller blocks.
                let inode = data.get(offset..offset + d.inode_bytes());
                show_logged(d, n, inode.ok_or_else(bad)?, out)?;
            }
            if wanted.contents {
                hex(&data, out)?;
            }
        }
        Ok(count)
    }
    fn revoke(
        &mut self,
        block: &[u8],
        (at, sequence): (usize, usize),
        wanted: &Wanted,
        out: &mut impl Write,
    ) -> Result<()> {
        if wanted.all {
            writeln!(
                out,
                "Dumping revoke block, sequence {sequence}, at block {at}:"
            )?;
        }
        let (targets, sound) = self.log.revoked(block);
        if !sound {
            return refuse(format!(
                "the revoke block at {at} has a length that cannot be true"
            ));
        }
        for target in targets {
            if wanted.all {
                writeln!(out, "  Revoke FS block {target}")?;
            } else if wanted.block == Some(target) {
                writeln!(
                    out,
                    "  Revoke FS block {target} at block {at}, sequence {sequence}"
                )?;
            }
        }
        Ok(())
    }
}
/// An inode as the journal has it.
fn show_logged(d: &Disk, n: usize, b: &[u8], out: &mut impl Write) -> Result<()> {
    writeln!(out, "    (inode block for inode {n}):")?;
    let kind = format!("{:<15}", type_name(mode(b)));
    d.fields(n, b, ("    ", kind), out)?;
    if d.has_sums() {
        writeln!(out, "Inode checksum: 0x{:08x}", stored_sum(b))?;
    }
    if matches!(mode(b) >> 12, 4 | 8) && !has_extents(b) && !is_inline(b) {
        write!(out, "    Blocks:  ")?;
        for i in 0..15 {
            let block = long(b, 40 + 4 * i);
            if block != 0 {
                write!(out, "({i}+1): {block} ")?;
            }
        }
        writeln!(out)?;
    }
    Ok(())
}
/// Show bytes as numbers of 32 bits, then the characters in the order of the bytes.
fn hex(data: &[u8], out: &mut impl Write) -> Result<()> {
    for (i, line) in data.chunks(16).enumerate() {
        write!(out, "    {:04x}:  ", i * 16)?;
        for number in line.chunks_exact(4) {
            write!(out, "{:08x} ", long(number, 0))?;
        }
        for number in line.chunks_exact(4) {
            for &c in number {
                let shown = if (b' '..=b'~').contains(&c) { c } else { b'.' };
                out.write_all(&[shown])?;
            }
        }
        writeln!(out)?;
    }
    Ok(())
}

impl Session {
    pub(super) fn dump_log(
        &self,
        d: &Disk,
        f: &mut File,
        rest: &[&[u8]],
        out: &mut impl Write,
    ) -> Result<()> {
        let mut wanted = Wanted::default();
        let (mut backup, mut head) = (false, false);
        let (mut from, mut operands) = (None, Vec::new());
        let mut words = rest.iter().copied();
        while let Some(word) = words.next() {
            let Some(letters) = word.strip_prefix(b"-").filter(|l| !l.is_empty()) else {
                operands.push(word);
                continue;
            };
            let mut letters = letters;
            while let Some((&c, after)) = letters.split_first() {
                letters = after;
                match c {
                    b'a' => wanted.all = true,
                    b'c' => wanted.contents = true,
                    b'O' => wanted.old = true,
                    b's' => backup = true,
                    b'S' => head = true,
                    b'b' | b'i' | b'f' | b'n' => {
                        let value = if after.is_empty() {
                            words.next()
                        } else {
                            Some(after)
                        };
                        letters = b"";
                        let Some(value) = value else {
                            let c = char::from(c);
                            writeln!(
                                bu_sys::messages(),
                                "logdump: option requires an argument -- '{c}'"
                            )?;
                            return Err(usage());
                        };
                        let number = |what: &str| match natural(value) {
                            Some(n) => Ok(n as usize),
                            None => refuse(format!("Bad {what} number - {}", show(value))),
                        };
                        match c {
                            b'b' => wanted.block = Some(number("block")?),
                            b'n' => wanted.count = Some(number("log counts")?),
                            b'f' => from = Some(value),
                            _ => {
                                let n = d.resolve(f, self.here, value)?;
                                let place = d.inode_offset(f, n)?;
                                let (block, offset) = (place / d.size, place % d.size);
                                writeln!(
                                    out,
                                    "Inode {n} is at group {}, block {block}, offset {offset}",
                                    (n - 1) / d.ipg
                                )?;
                                wanted.inode = Some((n, block, offset));
                            }
                        }
                    }
                    _ => {
                        let c = show(&[c]);
                        writeln!(bu_sys::messages(), "logdump: invalid option -- '{c}'")?;
                        return Err(usage());
                    }
                }
            }
        }
        if let Some((_, block, _)) = wanted.inode {
            wanted.block.get_or_insert(block);
        }
        let dest = match operands.as_slice() {
            [] => None,
            [dest] => Some(*dest),
            _ => return Err(usage()),
        };
        let unopened = |e: &Error, path| during(e, &format!("opening {} for logdump", show(path)));
        let mut own = match from {
            Some(path) => {
                Some(File::open(OsStr::from_bytes(path)).map_err(|e| unopened(&e, path))?)
            }
            None => None,
        };
        // The output is emptied only when it is neither the image nor the file with
        // the journal, under any name.
        let sources: Vec<&File> = std::iter::once(&*f).chain(&own).collect();
        let mut file = match dest {
            Some(dest) => Some(
                destination(&sources, OsStr::from_bytes(dest), 0o666)
                    .and_then(|file| file.set_len(0).map(|()| file))
                    .map_err(|e| unopened(&e, dest))?,
            ),
            None => None,
        };
        let journal = match &mut own {
            Some(own) => {
                let mut start = read(own, 0, 1024)?;
                if held(own, 1024, 1024)? > 1 {
                    // A device for a journal has a superblock of ext4 before that of the journal.
                    let sb = read(own, 1024, 1024)?;
                    let size = 1024usize.checked_shl(long(&sb, 24) as u32).unwrap_or(0);
                    if word(&sb, 56) == 0xef53 && (1024..=1 << 16).contains(&size) {
                        writeln!(out, "Ext2 superblock header found.")?;
                        start = read(own, (1024 / size + 1) * size, 1024)?;
                    }
                }
                let size = high(&start, 12);
                let places = 0..held(own, 1024.max(size), 0)?.min(high(&start, 16));
                if size.is_power_of_two() && (1024..=1 << 16).contains(&size) {
                    Some((own, start, places.collect(), size))
                } else {
                    None
                }
            }
            None => {
                let places = self.journal_blocks(d, f, backup)?;
                let first = *places.first().ok_or_else(bad)?;
                let start = d.block(f, first)?;
                Some((f, start, places, d.size))
            }
        };
        let Some((file_of, start, places, size)) =
            journal.filter(|(_, start, _, _)| high(start, 0) == MAGIC)
        else {
            return writeln!(out, "Journal superblock magic number invalid!");
        };
        let mut log = Log::new(start, places);
        let fast = high(&log.head, 4) == 4 && high(&log.head, 0x28) & FAST_COMMITS != 0;
        log.end = log.end.min(log.places.len());
        let mut journal = Journal {
            file: file_of,
            log,
            size,
        };
        let mut write = |out: &mut dyn Write| {
            let mut out = out;
            if head {
                d.journal_head(&journal.log.head, (true, fast), &mut out)?;
                writeln!(out)?;
            }
            journal.show(d, &wanted, &mut out)?;
            if fast || d.compat() & FAST_COMMIT != 0 {
                journal.show_fast(&mut out)?;
            }
            Ok(())
        };
        match &mut file {
            Some(file) => {
                let mut to = io::BufWriter::new(file);
                let done = write(&mut to);
                to.flush()?;
                done
            }
            None => write(out),
        }
    }
    /// Where the blocks of the journal lie, by its inode, or by what the superblock
    /// keeps of that.
    fn journal_blocks(&self, d: &Disk, f: &mut File, backup: bool) -> Result<Vec<usize>> {
        let n = long(&d.sb, 0xe0);
        if d.compat() & JOURNAL == 0 || n == 0 {
            return refuse("filesystem has no journal");
        }
        let mut inode = d.load_inode(f, n)?;
        if backup {
            // The kernel.org ext4 documentation: 1 says that it is a copy of the
            // pointers of the inode, with the two halves of its size after them.
            if d.sb[0xfd] != 1 {
                return refuse("the superblock keeps nothing of the journal");
            }
            inode[40..100].copy_from_slice(&d.sb[0x10c..0x148]);
        }
        let mut places = Vec::new();
        for run in d
            .map(f, n, &inode)
            .map_err(|e| during(&e, "reading journal"))?
        {
            if let Use::Data(_) = run.place {
                places.extend(run.block..run.block + run.count);
            }
        }
        Ok(places)
    }
}
