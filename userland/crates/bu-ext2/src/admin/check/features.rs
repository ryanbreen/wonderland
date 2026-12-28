//! The files that a volume has for a feature, made and removed while nothing uses
//! it, as tune2fs does: the journal, and the list of orphans.
use super::super::layout::*;
use super::super::*;
use super::edit::{refuse, Editor};
use super::volume::End;
use crate::make::orphan_blocks;
use crate::make::quota::{FILES, IMMUTABLE};

const JOURNAL_INODE: usize = 8;

/// What has to be done for the features of a volume besides changing their bits.
#[derive(Clone, Default, PartialEq)]
pub(in crate::admin) struct Work {
    pub no_journal: bool,
    /// The number of blocks of a new journal.
    pub journal: Option<usize>,
    pub no_orphans: bool,
    pub orphans: bool,
    /// The descriptors of groups have other checksums.
    pub sums: bool,
    /// The files that count users, groups, and projects, to be made or removed.
    pub quotas: [Option<bool>; 3],
}

/// Give a volume a superblock with other bits, and do the work for them. The copies of
/// the superblock are left to the caller.
pub(in crate::admin) fn rework(
    f: &mut File,
    disk: Disk,
    (sb, work): (&[u8], &Work),
    log: Option<&mut Undo>,
) -> Result<()> {
    let mut ed = Editor::new(f, disk, true, log)?;
    if let Some(why) = ed.refused() {
        return refuse(why);
    }
    ed.rework(sb, work)?;
    let v = &mut ed.v;
    v.commit(End::Skipped)?;
    if work.sums {
        for g in 1..v.count() {
            // Those of a meta group are not read.
            let copies = v.disk.copies(g);
            if let Some((first, count)) = copies.descriptors.filter(|_| !copies.single) {
                v.keep([first..first + count])?;
                let bytes = v.table.len().min(count * v.disk.size);
                write(v.f, first * v.disk.size, &v.table[..bytes])?;
            }
        }
        v.f.sync_all()?;
    }
    Ok(())
}

impl Editor<'_> {
    fn rework(&mut self, sb: &[u8], work: &Work) -> Result<()> {
        if *work
            != (Work {
                sums: work.sums,
                ..Work::default()
            })
        {
            // The new superblock can say that the volume needs a check.
            self.load()?;
        }
        self.change(|ed| {
            let had = ed.v.disk.restrict() & GROUP_SUMS != 0;
            ed.v.disk.sb.copy_from_slice(sb);
            if work.sums {
                // The table of inodes was made whole for a volume without them.
                let flags = if had { 0 } else { TABLE_ZEROED };
                for g in 0..ed.v.count() {
                    ed.v.describe(g, |d| d.set(flags));
                }
            }
            if work.no_orphans {
                let n = long(&ed.v.disk.sb, 0x280);
                ed.v.no_orphan_file();
                ed.empty(n)?;
                if !ed.v.free_inode(n, false)? {
                    return refuse(format!(
                        "the bitmap does not fit inode {n}: run e2fsck first"
                    ));
                }
            }
            if work.no_journal {
                ed.drop_journal()?;
            }
            if let Some(count) = work.journal {
                // Some more lead to them.
                if ed.v.room() < count + count / 64 + 8 {
                    return refuse(FULL);
                }
                ed.v.make_journal(count)?;
                ed.overhead(count as isize);
            }
            if work.orphans {
                ed.make_orphan_file()?;
            }
            let mut new = [None; 3];
            for (kind, (number, _, at)) in FILES.into_iter().enumerate() {
                match work.quotas[kind] {
                    Some(true) if kind < 2 => new[kind] = Some(number),
                    // One without a name has any inode that is free.
                    Some(true) => new[kind] = Some(ed.take(2, false)?),
                    Some(false) => {
                        let n = long(&ed.v.disk.sb, at);
                        put32(&mut ed.v.disk.sb, at, 0);
                        ed.empty(n)?;
                        if kind == 2 {
                            ed.v.free_inode(n, false)?;
                        }
                    }
                    None => {}
                }
            }
            if new != [None; 3] {
                ed.v.make_quotas(new)?;
            }
            Ok(())
        })
    }
    /// Take all blocks from an inode, and clear it.
    fn empty(&mut self, n: usize) -> Result<()> {
        self.load()?;
        let inode = self.v.inode(n)?;
        let runs = self.v.disk.map(self.v.f, n, &inode)?;
        let mut blocks: Vec<_> = runs
            .iter()
            .flat_map(|run| run.block..run.block + run.count)
            .collect();
        if !self.v.free_blocks(&mut blocks)? {
            return refuse(format!(
                "the bitmaps do not fit inode {n}: run e2fsck first"
            ));
        }
        for at in blocks {
            self.v.blocks.release(at);
        }
        self.v.edit_inode(n, |inode| inode.fill(0))
    }
    fn drop_journal(&mut self) -> Result<()> {
        let sb = &mut self.v.disk.sb;
        let n = long(sb, 0xe0);
        // On a device of its own it stays there.
        put32(sb, 0xe4, 0);
        sb[0xd0..0xe0].fill(0);
        self.v.forget_journal(true);
        if n == JOURNAL_INODE {
            let count = long(&self.v.inode(n)?, 4) / self.v.disk.size;
            self.empty(n)?;
            self.overhead(-(count as isize));
            Ok(())
        } else if n != 0 {
            // A file with a name, which can be removed like any other from now on.
            self.v.edit_inode(n, |inode| {
                let flags = long(inode, 32) & !IMMUTABLE;
                put32(inode, 32, flags);
            })
        } else {
            Ok(())
        }
    }
    /// The kernel takes the number of blocks that files can never have from the
    /// superblock, unless it is 0.
    fn overhead(&mut self, more: isize) {
        let sb = &mut self.v.disk.sb;
        let now = long(sb, 0x248);
        if now != 0 {
            put32(sb, 0x248, now.saturating_add_signed(more));
        }
    }
    fn make_orphan_file(&mut self) -> Result<()> {
        let n = self.take(2, false)?;
        let count = orphan_blocks(self.v.disk.blocks);
        if self.v.room() < count + 8 {
            return refuse(FULL);
        }
        let inode = self.v.new_inode(0o100600, 1, count * self.v.disk.size);
        self.v.stage_inode(n, inode)?;
        self.v.fill_orphan_file(n, count)?;
        let features = self.v.disk.compat() | ORPHAN_FILE;
        put32(&mut self.v.disk.sb, 92, features);
        put32(&mut self.v.disk.sb, 0x280, n);
        Ok(())
    }
}

const FULL: &str = "Could not allocate block in ext2 filesystem ";
