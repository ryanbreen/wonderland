//! The files that a volume has for a feature, made and removed while nothing uses
//! it, as tune2fs does: the journal, and the list of orphans.
use super::super::files::{length, mode};
use super::super::layout::*;
use super::super::*;
use super::edit::{refuse, Editor};
use super::volume::End;
use crate::make::quota::{FILES, IMMUTABLE};

const JOURNAL_INODE: usize = 8;

/// A journal that is made.
#[derive(Clone, Copy, PartialEq)]
pub(in crate::admin) struct NewJournal {
    pub count: usize,
    /// How many of its blocks are for fast commits.
    pub fast: usize,
    /// Where it begins, unless some others there are in use.
    pub from: Option<usize>,
}
/// What has to be done for the features of a volume besides changing their bits.
#[derive(Clone, Default, PartialEq)]
pub(in crate::admin) struct Work {
    pub no_journal: bool,
    pub journal: Option<NewJournal>,
    /// The device of a journal whose list of users changes: this one goes from it, and the
    /// volume comes, if it still says that it uses it. That is left to the caller.
    pub apart: Option<(PathBuf, Vec<u8>)>,
    pub no_orphans: bool,
    /// The number of blocks of a new list of orphans.
    pub orphans: Option<usize>,
    /// Indexes of directories become blocks of names.
    pub flat: bool,
    /// The volume gets a block that keeps two hosts apart, signed with this name.
    pub protect: Option<OsString>,
    pub unprotect: bool,
    /// The descriptors of groups have other checksums.
    pub sums: bool,
    /// All metadata gets checksums, or loses them, or has them start from another number.
    pub all_sums: bool,
    /// The journal on another device goes with changes that it still holds, so that the
    /// bitmaps may be wrong.
    pub given_up: bool,
    /// The files that count users, groups, and projects, to be made or removed.
    pub quotas: [Option<bool>; 3],
}

/// Give a volume a superblock with other bits, and do the work for them. The copies of
/// the superblock are left to the caller.
pub(in crate::admin) fn rework(
    f: &mut File,
    mut disk: Disk,
    (sb, work): (&[u8], &Work),
    log: Option<&mut Undo>,
) -> Result<()> {
    if work.given_up {
        let features = disk.incompat() & !NEEDS_RECOVERY;
        put32(&mut disk.sb, 96, features);
    }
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
        // These need no blocks.
        let light = Work {
            sums: work.sums,
            no_journal: work.given_up,
            given_up: work.given_up,
            ..Work::default()
        };
        if *work != light {
            // The new superblock can say that the volume needs a check.
            self.load()?;
        }
        let mut moved = false;
        self.change(|ed| {
            ed.sure_of(work)?;
            let had = ed.v.disk.restrict() & (GROUP_SUMS | METADATA_SUMS) != 0;
            let old = ed.v.disk.clone();
            let found = if work.all_sums || work.flat {
                ed.empty_orphans()?;
                Some(ed.survey()?)
            } else {
                None
            };
            ed.v.disk.sb.copy_from_slice(sb);
            if work.sums {
                for g in 0..ed.v.count() {
                    ed.v.describe(g, |d| {
                        if !had {
                            // The table of inodes was made whole for a volume without them,
                            // where nobody looked at the other flags.
                            d.clear(INODES_UNUSED | BLOCKS_UNUSED);
                            d.unused(0);
                            d.set(TABLE_ZEROED);
                        }
                    });
                }
            }
            if let Some(found) = found.as_ref().filter(|_| work.flat) {
                ed.flatten(found)?;
            }
            let found = found.filter(|_| work.all_sums);
            if let Some(found) = &found {
                ed.v.disk.seed = seed_of(sb);
                // Until all have the new ones.
                ed.v.disk.unchecked = true;
                ed.sum_maps(&old)?;
                if ed.fit_folders(found)? {
                    moved = true;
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
            if let Some(journal) = work.journal {
                let count = journal.count;
                // Some more lead to them.
                if ed.v.room() < ed.v.needed(count, count / 64 + 8) {
                    return refuse(FULL);
                }
                ed.v.make_journal(journal)?;
                ed.overhead(count as isize);
            }
            if let Some(count) = work.orphans {
                ed.make_orphan_file(count)?;
            }
            if work.unprotect {
                ed.unprotect()?;
            }
            if let Some(name) = &work.protect {
                ed.protect(name)?;
            }
            let mut new = [None; 3];
            for (kind, (number, _, at)) in FILES.into_iter().enumerate() {
                match work.quotas[kind] {
                    Some(true) if kind < 2 => new[kind] = Some(number),
                    // One without a name has any inode that is free.
                    Some(true) => {
                        let n = ed.take(2, false)?;
                        ed.v.edit_inode(n, |inode| inode.fill(0))?;
                        new[kind] = Some(n);
                    }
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
            if new != [None; 3] && !ed.v.make_quotas(new)? {
                return refuse(FULL);
            }
            if moved {
                ed.v.quotas()?;
            }
            if let Some(found) = found {
                if let Some(n) = ed.v.orphan_file() {
                    let inode = ed.v.inode(n)?;
                    for at in ed.v.data_blocks(&inode, n)? {
                        ed.v.empty_list(n, &inode, at);
                    }
                }
                if ed.v.disk.has_sums() {
                    ed.sum_inodes(&found, old.has_sums())?;
                }
            }
            Ok(())
        })
    }
    /// The list of orphans is written again, so nothing may be in it.
    fn empty_orphans(&mut self) -> Result<()> {
        let Some(n) = self.v.orphan_file() else {
            return Ok(());
        };
        let inode = self.v.inode(n)?;
        for at in self.v.data_blocks(&inode, n)? {
            let block = self.v.block(at)?;
            if block[..block.len() - 8].iter().any(|&b| b != 0) {
                return refuse("files wait for their end: run e2fsck first");
            }
        }
        Ok(())
    }
    /// The files that go must be what the superblock says that they are. Without checksums
    /// its numbers can be damaged, and lead to a file of someone.
    fn sure_of(&mut self, work: &Work) -> Result<()> {
        let sb = &self.v.disk.sb;
        let (journal, orphans) = (long(sb, 0xe0), long(sb, 0x280));
        let quotas = FILES.map(|(_, _, at)| long(sb, at));
        if work.no_orphans && !(self.is_own(orphans)? && self.v.orphan_file_fits()?) {
            return doubtful("list of orphans", orphans);
        }
        let named = journal != 0 && journal != JOURNAL_INODE;
        if work.no_journal && named && self.v.journal_in(journal)?.is_none() {
            return doubtful("journal", journal);
        }
        for (kind, n) in quotas.into_iter().enumerate() {
            match work.quotas[kind] {
                Some(false) if !self.is_quota(kind, n)? => return doubtful("quota file", n),
                Some(true) if kind < 2 => {
                    // What it says of its blocks may be older than the files that have them.
                    let n = FILES[kind].0;
                    let inode = self.v.inode(n)?;
                    if mode(&inode) != 0 && word(&inode, 26) != 0 {
                        return doubtful("new quota file", n);
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
    /// Whether an inode past the reserved ones can be one that the volume itself keeps.
    fn is_own(&mut self, n: usize) -> Result<bool> {
        if !(self.v.first_inode()..=self.v.inodes()).contains(&n) {
            return Ok(false);
        }
        // With checksums, the number is the one that was written. The first of these says
        // whether some names could not be read.
        Ok(self.v.disk.has_sums() || {
            let names = self.v.names()?;
            names[n] == 0 && names[0] == 0
        })
    }
    fn is_quota(&mut self, kind: usize, n: usize) -> Result<bool> {
        let placed = if kind < 2 {
            n == FILES[kind].0
        } else {
            self.is_own(n)?
        };
        if !placed {
            return Ok(false);
        }
        let inode = self.v.inode(n)?;
        if mode(&inode) >> 12 != 8 {
            return Ok(false);
        }
        let Some(&first) = self.v.data_blocks(&inode, n)?.first() else {
            return Ok(false);
        };
        Ok(long(&self.v.block(first)?, 0) == FILES[kind].1 as usize)
    }
    /// Take all blocks from an inode, and clear it.
    fn empty(&mut self, n: usize) -> Result<()> {
        self.load()?;
        let inode = self.v.inode(n)?;
        if mode(&inode) >> 12 != 8 || word(&inode, 26) != 1 {
            return refuse(format!(
                "inode {n} is no file of the file system itself: run e2fsck first"
            ));
        }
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
            let count = length(&self.v.inode(n)?) / self.v.disk.size;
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
    /// Take a block that says which host has the volume.
    fn protect(&mut self, name: &OsStr) -> Result<()> {
        self.load()?;
        if self.v.room() == 0 {
            return refuse(FULL);
        }
        self.v.near = self.v.disk.first;
        let at = self.v.fresh(1)?.start;
        let sb = &mut self.v.disk.sb;
        if word(sb, 0x166) == 0 {
            put(sb, 0x166, 5);
        }
        put32(sb, 0x168, at & 0xffff_ffff);
        put32(sb, 0x16c, at >> 32);
        let block = sign::fresh(&self.v.disk, name)?;
        self.v.stage(at, block);
        Ok(())
    }
    fn unprotect(&mut self) -> Result<()> {
        self.load()?;
        let sb = &mut self.v.disk.sb;
        let at = long(sb, 0x168) | long(sb, 0x16c) << 32;
        put(sb, 0x166, 0);
        put32(sb, 0x168, 0);
        put32(sb, 0x16c, 0);
        if !self.v.free_blocks(&mut [at])? {
            return refuse(format!(
                "the bitmap does not fit block {at}: run e2fsck first"
            ));
        }
        self.v.blocks.release(at);
        Ok(())
    }
    fn make_orphan_file(&mut self, count: usize) -> Result<()> {
        let n = self.take(2, false)?;
        if self.v.room() < self.v.needed(count, 8) {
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

fn doubtful(what: &str, n: usize) -> Result<()> {
    refuse(format!(
        "inode {n} cannot be the {what} that the superblock names: run e2fsck -f first"
    ))
}

const FULL: &str = "Could not allocate block in ext2 filesystem ";

#[cfg(test)]
mod tests {
    use super::super::tests::{repair, volume_of};
    use super::*;
    use crate::Format;

    fn done(f: &mut File, change: impl Fn(&mut Vec<u8>), work: &Work) -> Result<()> {
        let disk = Disk::open(f, How::default())?;
        let mut sb = disk.sb.clone();
        change(&mut sb);
        rework(f, disk, (&sb, work), None)
    }

    /// Without checksums, one bit makes the inode 4 of the quota of groups the inode 12 of
    /// a file, and nothing shows it but the file itself.
    #[test]
    fn a_wrong_number_in_the_superblock_costs_no_file() {
        let options = Format {
            restrict: SPARSE | QUOTA,
            ..Format::default()
        };
        let (mut f, _, _) = volume_of("numbers", options);
        let good = read(&mut f, 0, 4 << 20).unwrap();
        let quota = |kind: usize| Work {
            quotas: std::array::from_fn(|i| (i == kind).then_some(false)),
            ..Work::default()
        };
        let orphans = Work {
            no_orphans: true,
            ..Work::default()
        };
        for (at, work) in [
            (0x240, quota(0)),
            (0x244, quota(1)),
            (0x26c, quota(2)),
            (0x280, orphans),
        ] {
            for n in [12u32, 3, 9999, 0] {
                if (at, n) == (0x240, 3) {
                    continue;
                }
                write(&mut f, 0, &good).unwrap();
                write(&mut f, 1024 + at, &n.to_le_bytes()).unwrap();
                let before = read(&mut f, 0, 4 << 20).unwrap();
                assert!(done(&mut f, |_| {}, &work).is_err(), "{at:x} {n}");
                assert!(read(&mut f, 0, 4 << 20).unwrap() == before, "{at:x} {n}");
            }
        }
        // With the right numbers they go, and nothing is wrong after that.
        write(&mut f, 0, &good).unwrap();
        let work = Work {
            quotas: [Some(false), Some(false), None],
            ..Work::default()
        };
        done(&mut f, |sb| put32(sb, 100, SPARSE), &work).unwrap();
        assert!(!repair(&mut f).unwrap().repaired);
        // An inode of quota that has blocks when nothing should be there can name those of
        // a file.
        let table = long(&read(&mut f, 2048, 32).unwrap(), 8) * 1024;
        let file = read(&mut f, table + 11 * 128, 128).unwrap();
        write(&mut f, table + 2 * 128, &file).unwrap();
        let work = Work {
            quotas: [Some(true), None, None],
            ..Work::default()
        };
        let before = read(&mut f, 0, 4 << 20).unwrap();
        assert!(done(&mut f, |sb| put32(sb, 100, SPARSE | QUOTA), &work).is_err());
        assert!(read(&mut f, 0, 4 << 20).unwrap() == before);
    }

    /// The flags of a group count only with its checksum, and may be anything before.
    #[test]
    fn new_checksums_of_groups_make_no_old_flag_count() {
        let options = Format {
            restrict: SPARSE,
            ..Format::default()
        };
        let (mut f, _, _) = volume_of("flags", options);
        write(&mut f, 2048 + 18, &[3, 0]).unwrap();
        write(&mut f, 2048 + 28, &[100, 0]).unwrap();
        let work = Work {
            sums: true,
            ..Work::default()
        };
        done(&mut f, |sb| put32(sb, 100, SPARSE | GROUP_SUMS), &work).unwrap();
        let group = read(&mut f, 2048, 32).unwrap();
        assert_eq!((word(&group, 18), word(&group, 28)), (TABLE_ZEROED, 0));
        assert!(!repair(&mut f).unwrap().repaired);
    }
}
