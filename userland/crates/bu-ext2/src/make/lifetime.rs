//! The count of kilobytes written, which the superblock keeps.
//!
//! The original writes through a cache of eight blocks, so that a block of the
//! inode table that is changed again after others pushed it out counts again.
//! When it writes the superblock, what the cache still holds is not counted.
use super::*;
use std::collections::BTreeSet;

const CACHE: usize = 8;

#[derive(Default)]
struct Cache {
    waiting: BTreeSet<usize>,
    written: BTreeSet<usize>,
    /// Blocks that are written, each as often as that happens.
    count: usize,
}
impl Cache {
    fn change(&mut self, block: usize) {
        self.waiting.insert(block);
    }
    /// So many other blocks come by, while one is used all along.
    fn pass(&mut self, blocks: usize, used: Option<usize>) {
        if blocks >= CACHE {
            let kept = used.filter(|block| self.waiting.remove(block));
            self.count += self.waiting.len();
            self.written.append(&mut self.waiting);
            self.waiting.extend(kept);
        }
    }
}

/// What the original counts for the making of the same filesystem.
pub(super) fn kilobytes(plan: &Plan<'_>) -> usize {
    let opt = &plan.opt;
    if opt.incompat & FLEX == 0
        && opt.restrict & (HUGE_FILE | GROUP_SUMS | DIR_NLINK | EXTRA_ISIZE | METADATA_SUMS) == 0
    {
        return 0;
    }
    let mut cache = Cache::default();
    let place = |inode: usize| (inode - 1) * opt.inode / opt.size;
    let first: &[usize] = if opt.sums() {
        &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]
    } else {
        &[1, 2, 11]
    };
    first.iter().for_each(|&n| cache.change(place(n)));
    cache.pass(directory_blocks(opt.size), Some(place(LOST_FOUND)));
    cache.change(place(ROOT));
    cache.change(place(LOST_FOUND));
    if opt.compat & RESIZE != 0 {
        cache.pass(plan.spare + 1, None);
        cache.change(place(RESIZE_INODE));
    }
    if opt.compat & JOURNAL != 0 && opt.apart.is_none() {
        if !plan.has_extents() {
            cache.pass(plan.journal.len(), None);
        }
        cache.change(place(JOURNAL_INODE));
    }
    for (_, number) in plan.quota_files() {
        cache.pass(CACHE, None);
        cache.change(place(number));
    }
    if opt.compat & ORPHAN_FILE != 0 {
        cache.pass(CACHE, plan.has_extents().then(|| place(plan.orphans())));
        cache.change(place(plan.orphans()));
    }
    let mut blocks = cache.count + cache.waiting.len() + plan.contents.len();
    let copied = plan.copied.parts.iter().map(|part| part.len);
    blocks += copied.sum::<usize>() / opt.size;
    if !plan.has_extents() {
        // All of the journal, and its first block again.
        blocks += plan.journal.len();
    }
    for g in 0..plan.groups {
        // The bitmaps that are not left out.
        blocks +=
            usize::from(!plan.is_unused(g)) + usize::from(plan.used_inodes(g) > 0 || !opt.flags());
    }
    let unit = opt.size / 1024;
    5 + blocks.saturating_sub(CACHE) * unit + (plan.gdt + 1) / unit
}
