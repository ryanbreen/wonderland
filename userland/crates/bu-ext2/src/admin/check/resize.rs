//! Another size for a volume. What each structure holds is from the kernel.org
//! ext4 documentation, and how large the smallest volume is, from what Debian's
//! resize2fs says of many disks.
//!
//! All is worked out in memory first, so that a volume that cannot have the new
//! size stays as it was. Then come two steps, each of which can be cut short. The
//! first moves what lies in the way to blocks and inodes that were free, and the
//! volume keeps its size and all of its files meanwhile. Whatever leads somewhere
//! else is written after what it leads to. The second writes what the groups say in
//! the new volume, and at the end the superblock, which makes it the volume.
use super::super::files::is_directory;
use super::super::layout::*;
use super::super::*;
use super::copies::{load, Source};
use super::edit::Editor;
use super::groups::ones;
use super::maps::{Blocks, USED};
use super::mend::Part;
use super::switch::{lead_to, Numbers, MOST};
use super::volume::{End, Volume};
use super::{understood, Halt, Mode, Request};
use crate::crc::inode_sum;
use crate::make::quota::FILES;
use std::collections::BTreeSet;
use std::ops::Range;

/// The blocks that the last group has at least, more than what it needs for itself.
const LAST: usize = 50;
const ROOM: usize = 7;
/// The pass that moves tables of inodes. They can go to where files were until then.
const TABLES: u8 = 5;

pub(in crate::admin) const NO_ROOM: Fault = Fault("No space left on device", 1);
pub(in crate::admin) const DAMAGED: Fault = Fault("The filesystem has errors", 1);
pub(in crate::admin) const TOO_MANY: Fault =
    Fault("New size results in too many block group descriptors.", 1);
const BAD_BLOCK: Fault = Fault(
    "A damaged block of the device lies where the group descriptors must go",
    1,
);
const COUNTS: Fault = Fault(
    "A block group has too many blocks or inodes for descriptors of 32 bytes",
    1,
);
const STABLE: Fault = Fault(
    "Files would need other inodes, which stable_inodes forbids",
    1,
);
const TWICE: Fault = Fault("Two things would have the same block", 1);

/// Free blocks that may be taken, by how many follow each other.
pub(in crate::admin) struct Room {
    sizes: BTreeSet<(usize, usize)>,
    pub left: usize,
    /// They go in clusters of so many.
    ratio: usize,
}
impl Room {
    fn new(runs: impl Iterator<Item = Range<usize>>, ratio: usize) -> Self {
        let sizes: BTreeSet<_> = runs.map(|run| (run.len(), run.start)).collect();
        Self {
            ratio,
            left: sizes.iter().map(|size| size.0).sum(),
            sizes,
        }
    }
    /// Take blocks before `end` that follow each other: as many as are wanted, from
    /// the shortest run that has them, or else a whole run.
    pub fn take(&mut self, end: usize, want: usize) -> Option<Range<usize>> {
        let asked = want;
        let want = want.next_multiple_of(self.ratio);
        let fits = |&&(_, start): &&(usize, usize)| start + want <= end;
        let found = self.sizes.range((want, 0)..).find(fits);
        let some = || self.sizes.iter().rev().find(|&&(_, start)| start < end);
        let (len, start) = *found.or_else(some)?;
        self.sizes.remove(&(len, start));
        let count = want.min(len).min(end - start);
        if count < len {
            self.sizes.insert((len - count, start + count));
        }
        self.left -= count;
        Some(start..start + count.min(asked))
    }
}

/// What is asked for.
pub(in crate::admin) struct Order<'a> {
    pub shape: Shape,
    /// The volume was checked, and nobody mounted it since.
    pub trusted: bool,
    /// Another size does as well, so one is refused at once where what is in the way is more than
    /// what is free. A file that moves can need less room than it had, but seldom does.
    pub any: bool,
    pub stride: Option<usize>,
    pub time: usize,
    pub bars: bool,
    /// What to print once it is known that the volume can have this size.
    pub title: &'a [u8],
    /// Keeps what blocks held, before anything is written.
    pub log: Option<&'a mut Undo>,
}
/// What a volume gets another number of.
#[derive(Clone, Copy)]
pub(in crate::admin) struct Shape {
    pub blocks: usize,
    /// The bytes of an inode, which can only be more.
    pub inode: usize,
    /// Whether numbers of blocks have 64 bits.
    pub wide: bool,
}
impl Shape {
    pub fn of(disk: &Disk) -> Self {
        Self {
            blocks: disk.blocks,
            inode: disk.inode_bytes(),
            wide: disk.incompat() & WIDE != 0,
        }
    }
}
/// How many blocks of descriptors a number of groups has.
fn descriptors(disk: &Disk, count: usize) -> usize {
    (count * disk.desc).div_ceil(disk.size)
}
/// How many blocks a group needs for itself.
fn needs(disk: &Disk, g: usize) -> usize {
    let copies = disk.copies(g);
    let table = copies.descriptors.map_or(0, |(_, count)| count);
    copies.superblock.iter().len() + table + copies.reserved + 2 + disk.table
}
/// The blocks that a group keeps for copies of the superblock and the descriptors.
fn copies(disk: &Disk, g: usize) -> Vec<Range<usize>> {
    let copies = disk.copies(g);
    let end = disk.span(g).end;
    let mut found: Vec<_> = copies.superblock.iter().map(|&at| at..at + 1).collect();
    if let Some((first, count)) = copies.descriptors {
        found.push(first..(first + count + copies.reserved).min(end));
    }
    found
}

/// The same volume in another shape, before anything is moved.
pub(in crate::admin) fn reshaped(old: &Disk, shape: Shape) -> Result<Disk> {
    let Shape {
        blocks,
        inode,
        wide,
    } = shape;
    let mut sb = old.sb.clone();
    let desc = match (old.incompat() & WIDE != 0, wide) {
        // The counts of a group have 16 bits there.
        (true, false) if (old.per / old.ratio).max(old.ipg) > 0xffff => return Err(COUNTS.into()),
        (true, false) => 32,
        (false, true) => 64,
        _ => old.desc,
    };
    if desc != old.desc {
        put32(&mut sb, 96, old.incompat() ^ WIDE);
        put(&mut sb, 0xfe, desc);
    }
    if inode != old.inode_bytes() {
        put(&mut sb, 88, inode);
    }
    let count = (blocks - old.first).div_ceil(old.per);
    if blocks <= old.first || u32::try_from(count * old.ipg).is_err() {
        return Err(TOO_MANY.into());
    }
    put32(&mut sb, 0, count * old.ipg);
    let reserved = old.wide(8, 0x154);
    let reserved = (reserved as u128 * blocks as u128 / old.blocks as u128) as usize;
    for (low, high, value) in [(4, 0x150, blocks), (8, 0x154, reserved)] {
        put32(&mut sb, low, value & 0xffff_ffff);
        if wide {
            put32(&mut sb, high, value >> 32);
        }
    }
    let table = (count * desc).div_ceil(old.size);
    if old.incompat() & META_BG != 0 {
        put32(&mut sb, 0x104, long(&old.sb, 0x104).min(table));
    } else {
        // What the table does not need is kept for it to grow.
        let mut room = 0;
        if old.compat() & RESIZE != 0 {
            let all = word(&sb, 206) + descriptors(old, old.count);
            room = all.saturating_sub(table).min(old.size / 4);
        }
        put(&mut sb, 206, room);
        let inodes = (old.ipg * inode).div_ceil(old.size);
        if 1 + table + room + 2 + inodes + LAST > old.per {
            return Err(TOO_MANY.into());
        }
    }
    if old.compat() & SPARSE_2 != 0 {
        let [one, two] = [0x24c, 0x250].map(|at| long(&sb, at));
        // The second copy is in the last group.
        let two = if two > 1 && count > 2 { count - 1 } else { 0 };
        put32(&mut sb, 0x24c, if one < count { one } else { 0 });
        put32(&mut sb, 0x250, two);
    }
    // Its own blocks are counted when it is mounted.
    put32(&mut sb, 0x248, 0);
    let how = How {
        unchecked: true,
        ..How::default()
    };
    let mut disk = Disk::of(sb, how)?;
    (disk.unchecked, disk.held) = (old.unchecked, old.held.max(blocks));
    Ok(disk)
}
/// How many of the blocks a volume can use: the last group must have some more than
/// it needs for itself.
pub(in crate::admin) fn usable(old: &Disk, blocks: usize) -> Result<usize> {
    let blocks = blocks / old.ratio * old.ratio;
    let shape = Shape {
        blocks,
        ..Shape::of(old)
    };
    let disk = reshaped(old, shape)?;
    let rest = (blocks - disk.first) % disk.per;
    let last = disk.count - 1;
    if last > 0 && rest > 0 && rest < needs(&disk, last) + LAST {
        return Ok(blocks - rest);
    }
    Ok(blocks)
}
/// The size of all the groups that a volume can have before anything must move, if
/// that is more than it has.
pub(in crate::admin) fn unmoved(disk: &Disk) -> Option<usize> {
    let more = usize::from(disk.compat() & RESIZE != 0) * word(&disk.sb, 206);
    let table = descriptors(disk, disk.count) + more;
    let blocks = disk.first + table * (disk.size / disk.desc) * disk.per;
    (disk.incompat() & META_BG == 0 && blocks > disk.blocks).then_some(blocks)
}
/// The smallest size that a volume can have. Where each inode keeps its number, the group of the
/// last one in use has to stay.
pub(in crate::admin) fn smallest(f: &mut File, disk: &Disk) -> Result<usize> {
    let least = estimate(disk);
    if disk.compat() & STABLE_INODES == 0 {
        return Ok(least);
    }
    for g in (1..disk.count).rev() {
        let group = disk.group(f, g)?;
        if ones(&disk.inode_map(f, g, &group)?, disk.ipg) == 0 {
            continue;
        }
        // The last group can hold copies that it does not have now.
        let shape = Shape {
            blocks: (disk.base(g) + disk.per).min(disk.blocks),
            ..Shape::of(disk)
        };
        let own = needs(&reshaped(disk, shape)?, g) + LAST;
        return Ok(least.max(disk.base(g) + own).min(disk.blocks));
    }
    Ok(least)
}
/// The same for a volume whose inodes can get other numbers.
pub(super) fn estimate(disk: &Disk) -> usize {
    let own: usize = (0..disk.count).map(|g| needs(disk, g)).sum();
    // This counts the block before the first one of a volume with blocks of 1 KiB.
    // The original counts free clusters like blocks.
    let free = disk.wide(12, 0x158) / disk.ratio;
    let data = (disk.blocks - free.min(disk.blocks)).saturating_sub(own);
    let files = long(&disk.sb, 0) - long(&disk.sb, 16).min(long(&disk.sb, 0));
    let meta = disk.incompat() & META_BG != 0;
    let all = if disk.compat() & RESIZE != 0 {
        word(&disk.sb, 206) + descriptors(disk, disk.count)
    } else {
        0
    };
    let two = disk.compat() & SPARSE_2 != 0;
    let backups = [0x24c, 0x250].iter().filter(|&&at| long(&disk.sb, at) > 0);
    let backups = backups.count();
    let (mut single, mut holders) = (0, 0);
    for n in 1..=disk.count {
        let g = n - 1;
        single += 2 + disk.table;
        if meta {
            single = single + needs(disk, g) - 2 - disk.table;
        } else if two {
            holders = n.min(backups + 1);
        } else {
            holders += usize::from(disk.backup(g));
        }
        let table = descriptors(disk, n);
        let each = 1 + table.max(all.min(table + disk.size / 4));
        let least = disk.first + single + holders * each + data;
        if n * disk.ipg < files || least > disk.first + n * disk.per {
            continue;
        }
        let holds = !meta
            && if two {
                g == 0 || holders > 1
            } else {
                disk.backup(g)
            };
        let last = if meta {
            needs(disk, g)
        } else {
            2 + disk.table + if holds { each } else { 0 }
        };
        return least.max(disk.base(g) + last + LAST).min(disk.blocks);
    }
    disk.blocks
}

/// Give a volume the number of blocks that was asked for.
pub(in crate::admin) fn resize(f: &mut File, mut order: Order, out: &mut dyn Write) -> Result<()> {
    let source = Source::default();
    let loaded = load(f, source, &mut |_| Ok(true))?;
    understood(&loaded.disk.sb)?;
    let quota = loaded.disk.restrict() & QUOTA != 0;
    if quota && word(&loaded.disk.sb, 58) & 3 != 1 {
        // The files of quota are written again after it, which needs the bitmaps to be right.
        return Err(DAMAGED.into());
    }
    if loaded.disk.restrict() & SHARED_BLOCKS != 0 {
        // A block that moves would have to move for all files that have it.
        return Err(super::unsupported("shared_blocks"));
    }
    let mut log = order.log.take();
    let request = Request {
        log: log.as_deref_mut(),
        ..Request::new(Mode::Read, order.time)
    };
    let mut volume = Volume::new(f, loaded, source, request, Box::new(|_, _| Ok(true)));
    let done = volume.resize(order, out);
    drop(volume);
    done.map_err(|e| {
        // Only the search for a free block ends like that.
        match Halt::of(&e) {
            Some(Halt::Stopped) => NO_ROOM.into(),
            _ => e,
        }
    })?;
    if quota {
        // Files can have more blocks or fewer for their trees after it, which count.
        let disk = Disk::open(f, How::default())?;
        let mut ed = Editor::new(f, disk, true, log)?;
        if ed.refused().is_none() {
            ed.change(|ed| {
                ed.load()?;
                ed.v.quotas()
            })?;
            ed.v.commit(End::Skipped)?;
        }
    }
    Ok(())
}

/// A line of dashes that a line of crosses replaces.
struct Bar<'a> {
    out: Option<&'a mut dyn Write>,
    most: usize,
    shown: usize,
}
impl<'a> Bar<'a> {
    const LENGTH: usize = 40;
    fn new(out: &'a mut dyn Write, bars: bool, pass: u8, label: &str, most: usize) -> Result<Self> {
        let mut out = Some(out).filter(|_| bars && most > 0);
        if let Some(out) = &mut out {
            let (dashes, back) = ("-".repeat(Self::LENGTH), "\u{8}".repeat(Self::LENGTH));
            write!(
                out,
                "Begin pass {pass} (max = {most})\n{label:<30}{dashes}{back}"
            )?;
            out.flush()?;
        }
        Ok(Self {
            out,
            most,
            shown: 0,
        })
    }
    fn at(&mut self, done: usize) -> Result<()> {
        if let Some(out) = &mut self.out {
            let crosses = done.min(self.most) * Self::LENGTH / self.most;
            if crosses > self.shown {
                write!(out, "{}", "X".repeat(crosses - self.shown))?;
                self.shown = crosses;
                if crosses == Self::LENGTH {
                    writeln!(out)?;
                }
                out.flush()?;
            }
        }
        Ok(())
    }
}

/// What a new size asks of the volume.
struct Plan {
    /// Where the bitmaps and the inodes of each group that stays go.
    places: Vec<[usize; 3]>,
    /// The blocks that files use.
    held: Blocks,
    /// The blocks that no file may keep.
    clear: Blocks,
    /// The block with the list of the room for more groups.
    double: Option<usize>,
    /// The block that keeps two hosts apart.
    sign: Option<usize>,
    /// The blocks that may be taken.
    free: Vec<Range<usize>>,
    /// The same behind the new end, for as long as the volume is not cut there.
    past: Vec<Range<usize>>,
}

impl Volume<'_> {
    fn blocks_like(&self) -> Blocks {
        Blocks::none(&self.disk)
    }
    fn resize(&mut self, mut order: Order, out: &mut dyn Write) -> Result<()> {
        // e2fsck would look at these again, and with new checksums it would not.
        let wrong = |group: Group| group.expected.is_some_and(|sum| sum != group.sum);
        let list = self.disk.compat() & RESIZE != 0;
        if (0..self.count()).any(|g| wrong(self.group(g)))
            || list && (self.inodes() < ROOM || self.places_of_room().is_empty())
        {
            return Err(DAMAGED.into());
        }
        let mut new = reshaped(&self.disk, order.shape)?;
        if let Some(stride) = order.stride {
            put(&mut new.sb, 0x164, stride);
        }
        let mut plan = self.plan(&new)?;
        let kept = new.count.min(self.count());
        let mut outside = false;
        for g in kept..self.count() {
            let group = self.group(g);
            let map = self.disk.inode_map(self.f, g, &group)?;
            outside |= ones(&map, self.disk.ipg) > 0;
        }
        if outside && self.disk.compat() & STABLE_INODES != 0 {
            return Err(STABLE.into());
        }
        let away = (0..self.count()).map(|g| {
            let [held, clear] = [&plan.held, &plan.clear].map(|set| set.map(g, self.disk.size));
            let both = held
                .iter()
                .zip(clear)
                .map(|(a, b)| (a & b).count_ones() as usize);
            both.sum::<usize>()
        });
        let away = away.sum::<usize>() * self.disk.ratio;
        let blocked = away > 0;
        if order.any && away > plan.free.iter().map(|run| run.len()).sum() {
            return Err(NO_ROOM.into());
        }
        let tables: Vec<_> = (0..kept)
            .map(|g| (g, self.group(g).table, plan.places[g][2]))
            .filter(|(_, from, to)| from != to)
            .collect();
        if outside || blocked || !order.trusted {
            match self.whole(true, None) {
                Ok(_) if !self.tally.errors && !self.tally.hidden => {}
                Err(e) if Halt::of(&e).is_none() => return Err(e),
                _ => return Err(DAMAGED.into()),
            }
            self.forget();
        }
        self.mode = Mode::Yes;
        let free = std::mem::take(&mut plan.free).into_iter();
        self.free = Some(Room::new(free, self.disk.ratio));
        if let Some(at) = plan.double {
            let at = if plan.clear.has(at) {
                self.fresh_low(1)?.start
            } else {
                at
            };
            plan.held.claim(at, 1, |_| {});
            plan.double = Some(at);
        }
        if let Some(was) = plan.sign {
            let mut at = was;
            if plan.clear.has(at) {
                at = self.fresh(1)?.start;
                self.copy(was, at, 1);
                put32(&mut self.disk.sb, 0x168, at & 0xffff_ffff);
                put32(&mut self.disk.sb, 0x16c, at >> 32);
            }
            plan.held.claim(at, 1, |_| {});
        }
        // The longest runs behind the new end.
        let mut past = std::mem::take(&mut plan.past);
        past.sort_by_key(|run| std::cmp::Reverse(run.len()));
        past.truncate(MOST);
        if blocked {
            self.move_blocks(&mut plan, new.blocks)?;
        }
        let last = new.count * new.ipg;
        let switch = if outside {
            let used = (last + 1..=self.inodes()).filter(|&n| self.nodes.state(n) & USED != 0);
            self.room_for_copy(used.count() * 8, new.blocks, &past)?
        } else if self.switches(&new) {
            self.room_for_copy(new.count * new.desc, new.blocks, &[])?
        } else {
            Vec::new()
        };
        if outside && self.room() < self.room_for_inodes(last)? {
            return Err(NO_ROOM.into());
        }
        // Nothing is written if this is wrong.
        occupied(&new, &plan)?;
        self.is_ours()?;
        // A file can be too long for where it lies.
        if self.f.metadata()?.is_file() && new.blocks > self.disk.held {
            set_length(self.f, new.blocks * self.disk.size)?;
        }
        out.write_all(order.title)?;
        out.flush()?;
        let steps = if new.count < self.count() {
            self.count()
        } else {
            0
        };
        self.write_moves((2, "Relocating blocks"), order.bars, out)?;
        let mut bar = Bar::new(out, order.bars, 3, "Scanning inode table", steps)?;
        let moved = if outside {
            self.move_inodes(&mut plan, last)?
        } else {
            Numbers::new()
        };
        self.write_moves((0, ""), false, &mut io::sink())?;
        bar.at(steps)?;
        let all = if order.bars {
            self.names_of(&moved)?
        } else {
            0
        };
        let mut bar = Bar::new(out, order.bars, 4, "Updating inode references", all)?;
        if !moved.is_empty() {
            // The journal, the file that lists orphans, /lost+found, and the file that counts
            // projects.
            for at in [0xe0, 0x280, 0x268, FILES[2].2] {
                if let Some(&to) = moved.get(&long(&self.disk.sb, at)) {
                    put32(&mut self.disk.sb, at, to);
                }
            }
            let held = self.begin_switch(&switch, &moved)?;
            self.renumber(&moved)?;
            self.write_marked()?;
            self.write_blocks(held)?;
        }
        bar.at(all)?;
        let widens = new.inode_bytes() != self.disk.inode_bytes();
        if widens {
            self.widen_inodes(&new, &plan)?;
        }
        for (g, from, to) in tables {
            if widens {
                break;
            }
            let group = self.group(g);
            self.copy(from, to, self.disk.table);
            self.taken.claim(to, self.disk.table, |_| {});
            self.describe(g, |d| d.places([group.block_map, group.inode_map, to]));
        }
        self.write_moves((TABLES, "Moving inode table"), order.bars, out)?;
        let switch = if outside { &[][..] } else { &switch };
        self.reshape(plan, switch, &mut order, out)
    }

    /// Whether a copy may be written there now. This is the only place that says so. What the
    /// volume had before it changes counts until the last superblock is written, also where it
    /// was moved away since: bitmaps, inodes, descriptors, copies of them, the journal,
    /// reserved blocks, and files. So does all that the volume gets.
    pub(super) fn is_free_now(&self, range: Range<usize>) -> bool {
        let busy = self.busy.iter().chain([&self.taken]);
        (self.disk.first..self.disk.blocks).contains(&range.start)
            && range.end <= self.disk.blocks
            && busy
                .into_iter()
                .all(|set| set.within(range.clone()).is_empty())
    }
    /// The runs of whole clusters in a range that `busy` does not have, group by group.
    fn gaps(&self, busy: &Blocks, range: Range<usize>) -> Vec<Range<usize>> {
        let ratio = self.disk.ratio;
        let mut shut = self.blocks_like();
        for run in busy.within(range.clone()) {
            shut.claim(run.start, run.len(), |_| {});
        }
        let mut found = Vec::new();
        for g in 0..self.count() {
            let span = self.disk.span(g);
            // A cluster at the end can lack some of its blocks.
            let end = span.end.min(range.end).saturating_sub(span.start) / ratio;
            runs(&shut.map(g, self.disk.size), end, false, |run| {
                let run = span.start + run.start * ratio..span.start + run.end * ratio;
                let run = run.start.max(range.start)..run.end;
                if !run.is_empty() {
                    found.push(run);
                }
            });
        }
        found
    }
    /// Whether the inodes or the descriptors get another size.
    fn switches(&self, new: &Disk) -> bool {
        (new.inode_bytes(), new.desc) != (self.disk.inode_bytes(), self.disk.desc)
    }
    /// Find out what is in the way, and where the bitmaps and tables go that are.
    fn plan(&mut self, new: &Disk) -> Result<Plan> {
        let (old, kept) = (self.disk.blocks, new.count.min(self.count()));
        // What the volume needs can lie in one cluster, and each block counts there.
        let each = || Blocks::new(self.disk.first, self.disk.per, self.disk.count, 1);
        let mut held = self.blocks_like();
        let mut busy = each();
        for g in 0..self.count() {
            let group = self.group(g);
            let map = self.disk.block_map(self.f, g, &group)?;
            let (start, ratio) = (self.disk.span(g).start, self.disk.ratio);
            runs(&map, self.clusters(g), true, |run| {
                for set in [&mut held, &mut busy] {
                    set.claim(start + run.start * ratio, run.len() * ratio, |_| {});
                }
            });
        }
        // Tables of a group can lie in another, so this is for all of them at once.
        let mut own = each();
        for g in 0..self.count() {
            let group = self.group(g);
            for (at, count) in [
                (group.block_map, 1),
                (group.inode_map, 1),
                (group.table, self.disk.table),
            ] {
                if !self.disk.places(g, at, count) {
                    return Err(DAMAGED.into());
                }
                own.claim(at, count, |_| {});
            }
            for range in copies(&self.disk, g) {
                own.claim(range.start, range.len(), |_| {});
            }
            for range in own.within(self.disk.span(g)) {
                held.remove(range);
            }
        }
        for range in own.within(self.disk.first..old) {
            held.remove(range);
        }
        // The bitmaps should have these, and nothing here depends on that.
        for range in own.within(self.disk.first..old) {
            busy.claim(range.start, range.len(), |_| {});
        }
        let (mut clear, mut away) = (each(), self.blocks_like());
        let mut avoid = own;
        for range in (0..kept).flat_map(|g| copies(new, g)) {
            let range = range.start.min(old)..range.end.min(old);
            if !range.is_empty() {
                clear.claim(range.start, range.len(), |_| {});
                away.claim(range.start, range.len(), |_| {});
                avoid.claim(range.start, range.len(), |_| {});
                busy.claim(range.start, range.len(), |_| {});
            }
        }
        for range in (0..self.count()).flat_map(|g| copies(&self.disk, g)) {
            clear.remove(range);
        }
        if new.blocks < old {
            clear.claim(new.blocks, old - new.blocks, |_| {});
            away.claim(new.blocks, old - new.blocks, |_| {});
            avoid.claim(new.blocks, old - new.blocks, |_| {});
        }
        let widens = new.inode_bytes() != self.disk.inode_bytes();
        let mut places = Vec::new();
        for g in 0..kept {
            let group = self.group(g);
            let mut found = [group.block_map, group.inode_map, group.table];
            for (i, count) in [(2, new.table), (0, 1), (1, 1)] {
                let at = found[i];
                let grows = i == 2 && widens;
                if !grows && clear.within(at..at + count).is_empty() {
                    continue;
                }
                let at = self.place(g, kept, count, &avoid, &held)?;
                clear.claim(at, count, |_| {});
                away.claim(at, count, |_| {});
                avoid.claim(at, count, |_| {});
                busy.claim(at, count, |_| {});
                found[i] = at;
            }
            places.push(found);
        }
        let free = self.gaps(&busy, self.disk.first..old.min(new.blocks));
        let past = self.gaps(&busy, new.blocks.min(old)..old);
        self.busy = Some(busy);
        let sign = self.disk.protected().filter(|&at| held.has(at));
        if let Some(at) = sign {
            held.remove(at..at + 1);
        }
        Ok(Plan {
            places,
            sign,
            double: self.double(&held)?.inspect(|&at| held.remove(at..at + 1)),
            held,
            clear: away,
            free,
            past,
        })
    }
    /// Find room for a bitmap or a table where the fewest blocks of files are.
    fn place(
        &self,
        g: usize,
        kept: usize,
        count: usize,
        avoid: &Blocks,
        held: &Blocks,
    ) -> Result<usize> {
        let groups = if self.disk.incompat() & FLEX != 0 {
            kept
        } else {
            1
        };
        let mut best = None;
        for g in (0..groups).map(|i| if groups == 1 { g } else { (g + i) % kept }) {
            let span = self.disk.span(g);
            let avoid = avoid.map(g, self.disk.per.div_ceil(8));
            let (held, ratio) = (held.map(g, self.disk.size), self.disk.ratio);
            runs(&avoid, span.len(), false, |run| {
                let mut inside = 0;
                for i in run.clone() {
                    inside += usize::from(bit(&held, i / ratio));
                    if i >= run.start + count {
                        inside -= usize::from(bit(&held, (i - count) / ratio));
                    }
                    if i + 1 >= run.start + count && best.is_none_or(|(least, _)| inside < least) {
                        best = Some((inside, span.start + i + 1 - count));
                    }
                }
            });
            if best.is_some_and(|(least, _)| least == 0) {
                break;
            }
        }
        best.map(|(_, at)| at).ok_or_else(|| NO_ROOM.into())
    }

    /// The block that lists the room for more groups.
    fn double(&mut self, held: &Blocks) -> Result<Option<usize>> {
        if self.disk.compat() & RESIZE == 0 {
            return Ok(None);
        }
        let inode = self.inode(ROOM)?;
        let at = long(&inode, 40 + 13 * 4);
        if at < self.disk.first || at >= self.disk.blocks || !held.has(at) {
            return Err(DAMAGED.into());
        }
        Ok(Some(at))
    }
    /// Move the blocks of files that are in the way.
    fn move_blocks(&mut self, plan: &mut Plan, end: usize) -> Result<()> {
        let bytes = self.disk.inode_bytes();
        let mut attributes = BTreeMap::new();
        for g in 0..self.count() {
            let known = self.nodes.known(g);
            let blocks = (known * bytes).div_ceil(self.disk.size);
            let table = self.run(self.group(g).table, blocks)?;
            for (i, inode) in table.chunks_exact(bytes).take(known).enumerate() {
                let n = g * self.disk.ipg + i + 1;
                let used = self.nodes.state(n) & USED != 0 || n == 1 && self.census.bad > 0;
                if used && n != ROOM {
                    self.move_file(n, inode, plan, end, &mut attributes)?;
                }
            }
        }
        Ok(())
    }
    fn move_file(
        &mut self,
        n: usize,
        inode: &[u8],
        plan: &mut Plan,
        end: usize,
        attributes: &mut BTreeMap<usize, usize>,
    ) -> Result<()> {
        let parts = self.lead(n, inode)?;
        let clear = &plan.clear;
        let blocked = |part: &Part| !clear.within(part.block..part.block + part.count).is_empty();
        let clusters = self.disk.ratio > 1 && n != 1;
        if parts.iter().any(blocked) {
            let (mut data, mut pool) = (Vec::new(), Vec::new());
            if clusters {
                let ratio = self.disk.ratio;
                let extents = files::has_extents(inode);
                (data, pool) = self.relocate(extents, &parts, &BTreeSet::new(), |at| {
                    let next = clear.after(at + ratio).unwrap_or(usize::MAX);
                    (clear.has(at), next)
                })?;
            }
            for part in parts.iter().filter(|_| !clusters) {
                let Some(first) = part.first else {
                    if !clear.has(part.block) {
                        pool.push(*part);
                    }
                    continue;
                };
                let mut keep = |block: usize, from: usize, count: usize| {
                    if count > 0 {
                        data.push(Part {
                            first: Some(first + from - part.block),
                            block,
                            count,
                            ..*part
                        });
                    }
                };
                let mut at = part.block;
                for range in clear.within(part.block..part.block + part.count) {
                    keep(at, at, range.start - at);
                    at = range.start;
                    if n == 1 {
                        // Past the end of the volume a damaged block does no harm.
                        if range.start < end {
                            return Err(BAD_BLOCK.into());
                        }
                        at = range.end;
                    }
                    while at < range.end {
                        let to = if files::has_extents(inode) {
                            self.fresh(range.end - at)?
                        } else {
                            self.fresh_low(range.end - at)?
                        };
                        if !part.unwritten {
                            self.copy(at, to.start, to.len());
                        }
                        keep(to.start, at, to.len());
                        at += to.len();
                    }
                }
                keep(at, at, part.block + part.count - at);
            }
            self.remake(n, &data, pool, true)?;
            let now = self.inode(n)?;
            if self.orphan_file() == Some(n) {
                // The checksum of each block counts where it lies.
                for at in self.data_blocks(&now, n)? {
                    if self.taken.has(at) {
                        self.empty_list(n, &now, at);
                    }
                }
            }
            let after = self.lead(n, &now)?;
            // Damaged blocks can lie in what the volume keeps for itself.
            let own: Vec<_> = parts
                .iter()
                .flat_map(|part| part.block..part.block + part.count)
                .filter(|&at| n == 1 && !plan.held.has(at))
                .collect();
            let spans = [self.spans(&parts), self.spans(&after)];
            change(&mut plan.held, spans)?;
            for at in own {
                plan.held.remove(at..at + 1);
            }
        }
        let Some(at) = self.attributes_at(inode).filter(|&at| plan.clear.has(at)) else {
            return Ok(());
        };
        let to = match attributes.get(&at) {
            Some(&to) => to,
            None => {
                let to = self.fresh(1)?.start;
                let block = self.block(at)?;
                self.stage_attributes(to, block);
                plan.held.remove(at..at + 1);
                claim(&mut plan.held, to..to + 1)?;
                *attributes.entry(at).or_insert(to)
            }
        };
        self.edit_inode(n, |inode| {
            put32(inode, 104, to & 0xffff_ffff);
            put(inode, 118, to >> 32);
        })
    }

    /// How many blocks the copies of inodes past the last one that stays can need,
    /// if there are inodes for them.
    fn room_for_inodes(&mut self, last: usize) -> Result<usize> {
        let free = (self.first_inode()..=last).filter(|&n| self.nodes.state(n) & USED == 0);
        let (mut free, mut need) = (free.count(), 0);
        for n in last + 1..=self.inodes() {
            if self.nodes.state(n) & USED == 0 {
                continue;
            }
            free = free.checked_sub(1).ok_or(NO_ROOM)?;
            if !self.disk.has_sums() {
                continue;
            }
            let inode = self.inode(n)?;
            let whole = is_directory(&inode) || self.orphan_file() == Some(n);
            let parts = self.lead(n, &inode)?;
            let all = parts.len();
            let parts: Vec<_> = parts.into_iter().filter(|p| p.first.is_some()).collect();
            let mut nodes = all - parts.len();
            if files::has_extents(&inode) && (whole || nodes > 0) {
                // Each block can be an extent of its own.
                let count: usize = parts.iter().map(|part| part.count).sum();
                nodes = count.div_ceil(80) + 4;
            }
            need += self.needed(0, nodes) + if whole { self.taken_by(parts) } else { 0 };
        }
        Ok(need)
    }
    /// How many blocks of directories name an inode that gets another number.
    fn names_of(&mut self, moved: &Numbers) -> Result<usize> {
        let mut count = 0;
        for i in 0..self.folders.len() {
            let n = self.folders[i].node;
            let inode = self.inode(n)?;
            for at in self.data_blocks(&inode, n)? {
                count += usize::from(lead_to(&mut self.block(at)?, moved));
            }
        }
        Ok(count)
    }
    /// Copy the inodes past the last one that stays, and say which numbers they get. Until
    /// something leads to the copies, they say that they were deleted.
    fn move_inodes(&mut self, plan: &mut Plan, last: usize) -> Result<Numbers> {
        let mut free = self.first_inode()..=last;
        let mut moved = Numbers::new();
        for n in last + 1..=self.inodes() {
            if self.nodes.state(n) & USED != 0 {
                let to = free.find(|&to| self.nodes.state(to) & USED == 0);
                moved.insert(n, to.ok_or(NO_ROOM)?);
            }
        }
        for (&n, &to) in &moved {
            self.move_inode(n, to, &moved, plan)?;
            self.delete(to)?;
        }
        Ok(moved)
    }
    /// Copy an inode, with a copy of each block whose checksum counts its number, so
    /// that the old one stays whole.
    fn move_inode(&mut self, n: usize, to: usize, moved: &Numbers, plan: &mut Plan) -> Result<()> {
        let inode = self.inode(n)?;
        let parts = self.lead(n, &inode)?;
        let folder = is_directory(&inode);
        let list = self.orphan_file() == Some(n);
        self.take_inode(to, folder)?;
        self.stage_inode(to, inode.clone())?;
        let nodes = files::has_extents(&inode) && parts.iter().any(|part| part.first.is_none());
        if !self.disk.has_sums() || files::is_inline(&inode) || !folder && !list && !nodes {
            return Ok(());
        }
        let seed = self.seed(to, &inode);
        let mut data = Vec::new();
        let clusters = self.disk.ratio > 1 && (folder || list);
        if clusters {
            let old = parts.iter().filter(|part| part.first.is_some());
            let old: Vec<_> = old.copied().collect();
            let extents = files::has_extents(&inode);
            (data, _) = self.relocate(extents, &old, &BTreeSet::new(), |_| (true, 0))?;
            for at in data
                .iter()
                .flat_map(|part| part.block..part.block + part.count)
            {
                if folder {
                    let mut b = self.block(at)?;
                    lead_to(&mut b, moved);
                    self.stage_page(at, b, seed)?;
                } else {
                    self.empty_list(to, &inode, at);
                }
            }
        }
        for part in parts
            .iter()
            .filter(|part| part.first.is_some() && !clusters)
        {
            let mut done = 0;
            while (folder || list) && done < part.count {
                let copy = if files::has_extents(&inode) {
                    self.fresh(part.count - done)?
                } else {
                    self.fresh_low(part.count - done)?
                };
                for (i, at) in copy.clone().enumerate() {
                    if folder {
                        let mut b = self.block(part.block + done + i)?;
                        lead_to(&mut b, moved);
                        self.stage_page(at, b, seed)?;
                    } else {
                        self.empty_list(to, &inode, at);
                    }
                }
                data.push(Part {
                    first: part.first.map(|first| first + done),
                    block: copy.start,
                    count: copy.len(),
                    ..*part
                });
                done += copy.len();
            }
            if !folder && !list {
                data.push(*part);
            }
        }
        self.remake(to, &data, Vec::new(), true)?;
        let now = self.inode(to)?;
        let after = self.lead(to, &now)?;
        let spans = [self.spans(&parts), self.spans(&after)];
        change(&mut plan.held, spans)
    }

    /// Write what was moved, so that each file is whole at all times: first that the
    /// new blocks are in use, then what they hold, and then the inodes that lead to
    /// them.
    fn write_moves(
        &mut self,
        (pass, label): (u8, &str),
        bars: bool,
        out: &mut dyn Write,
    ) -> Result<()> {
        if self.disk.staged.is_empty() && self.disk.copied.is_empty() {
            return Ok(());
        }
        self.enter_taken()?;
        self.write_marked()?;
        let maps: BTreeSet<_> = (0..self.count())
            .map(|g| self.group(g))
            .flat_map(|group| [group.block_map, group.inode_map])
            .collect();
        let edits = std::mem::take(&mut self.disk.staged);
        self.written += edits.len() * self.disk.size / 1024;
        let (maps, edits): (Vec<_>, Vec<_>) =
            edits.into_iter().partition(|(n, _)| maps.contains(n));
        self.write_blocks(maps)?;
        let (new, edits): (Vec<_>, Vec<_>) =
            edits.into_iter().partition(|&(n, _)| self.taken.has(n));
        let copies = std::mem::take(&mut self.disk.copied);
        let all = copies.values().map(|&(_, count)| count).sum::<usize>() + new.len();
        let mut bar = Bar::new(out, bars, pass, label, all)?;
        let (most, mut done) = ((1 << 20) / self.disk.size, 0);
        if pass != TABLES {
            // Files move to where nothing was.
            let to = copies.iter().map(|(&at, &(_, count))| at..at + count);
            for run in to.chain(new.iter().map(|&(at, _)| at..at + 1)) {
                let had = self.busy.as_ref().map(|busy| busy.within(run));
                assert!(
                    had.is_none_or(|had| had.is_empty()),
                    "a file would move to blocks that are in use"
                );
            }
        }
        self.keep(copies.iter().map(|(&at, &(_, count))| at..at + count))?;
        let mut data = Vec::new();
        for (at, (from, count)) in copies {
            for i in (0..count).step_by(most) {
                let bytes = most.min(count - i) * self.disk.size;
                data.resize(bytes, 0);
                read_into(self.f, (from + i) * self.disk.size, &mut data)?;
                write(self.f, (at + i) * self.disk.size, &data)?;
                self.written += bytes / 1024;
                done += most.min(count - i);
                bar.at(done)?;
            }
        }
        self.write_blocks(new)?;
        settle(self.f)?;
        bar.at(all)?;
        self.write_blocks(edits)?;
        for g in std::mem::take(&mut self.changed) {
            let (at, len) = (g * self.disk.desc, self.disk.desc);
            let place = self.disk.descriptor_offset(g);
            let block = place / self.disk.size;
            self.keep([block..block + 1])?;
            write(self.f, place, &self.table[at..at + len])?;
        }
        settle(self.f)
    }

    /// Write all that the groups of the volume say in its new size, and then the
    /// superblock.
    fn reshape(
        &mut self,
        plan: Plan,
        switch: &[Range<usize>],
        order: &mut Order,
        out: &mut dyn Write,
    ) -> Result<()> {
        let (state, held) = (word(&self.disk.sb, 58), self.disk.held * self.disk.size);
        let (old, before) = (self.disk.blocks, self.count());
        let mut disk = reshaped(&self.disk, order.shape)?;
        if let Some(stride) = order.stride {
            put(&mut disk.sb, 0x164, stride);
        }
        let marked = self.disk.sb.clone();
        let (size, desc) = (disk.size, disk.desc);
        let mut table = std::mem::take(&mut self.table);
        // The descriptors of groups that go stay until the superblock is written.
        let rest = table.split_off((disk.count * self.disk.desc).min(table.len()));
        let other = desc != self.disk.desc;
        if other {
            // The upper halves are 0 in a volume that can do without them.
            let whole = |old: &[u8]| {
                let mut new = vec![0; desc];
                new[..32].copy_from_slice(&old[..32]);
                new
            };
            table = table.chunks_exact(self.disk.desc).flat_map(whole).collect();
        }
        table.resize(disk.count * desc, 0);
        (self.disk, self.table) = (disk, table);
        self.written += size * self.disk.count / 1024;

        let (used, places) = occupied(&self.disk, &plan)?;
        let ipg = self.disk.ipg;
        let sums = self.disk.restrict() & (GROUP_SUMS | METADATA_SUMS) != 0;
        let regular = self.f.metadata()?.is_file();
        let mut blank = Vec::new();
        for (g, places) in places.into_iter().enumerate() {
            let zeros = regular && places[2] * size >= held;
            if g >= before && !sums && !zeros {
                blank.push(places[2]);
            }
            let was = self.group(g);
            if other && !was.says(INODES_UNUSED) {
                // Those of bitmaps have an upper half too.
                let map = self.block(was.inode_map)?;
                let sum = self.bitmap_sum(&map, ipg / 8);
                self.describe(g, |d| d.inode_map_sum(sum));
            }
            if g < before && was.inode_map != places[1] && !was.says(INODES_UNUSED) {
                // The old place can be past the end of the new volume.
                let map = read(self.f, was.inode_map * size, size)?;
                self.stage(places[1], map);
            }
            self.describe(g, |d| {
                d.places(places);
                if g >= before {
                    d.free_inodes(ipg);
                    if sums {
                        d.unused(ipg);
                        d.set(INODES_UNUSED | BLOCKS_UNUSED);
                        if zeros {
                            d.set(TABLE_ZEROED);
                        }
                    }
                }
            });
        }
        // The blocks of the old volume that change, and those of the new groups,
        // which no memory has to hold.
        let mut first = std::mem::take(&mut self.disk.staged);
        if let Some(double) = plan.double {
            let inode = self.inode(ROOM)?;
            self.list_room(double, inode)?;
        }
        // Some of the room for more groups can hold descriptors of the old volume.
        let last = std::mem::take(&mut self.disk.staged);
        let mut free = 0;
        let mut fresh = Vec::new();
        for g in 0..self.count() {
            let (group, n) = (self.group(g), self.clusters(g));
            let bytes = self.disk.per / self.disk.ratio / 8;
            let mut map = used.map(g, size);
            let left = n - ones(&map, n);
            free += left * self.disk.ratio;
            let bare = group.says(BLOCKS_UNUSED)
                && g + 1 < self.count()
                && self.disk.block_map(self.f, g, &group)?[..bytes] == map[..bytes];
            if !bare {
                super::maps::fill(&mut map, n..size * 8);
                let sum = self.bitmap_sum(&map, bytes);
                self.describe(g, |d| {
                    d.clear(BLOCKS_UNUSED);
                    d.block_map_sum(sum);
                });
                if g < before {
                    if self.block(group.block_map)? != map {
                        first.insert(group.block_map, map);
                    }
                } else {
                    fresh.push(g);
                }
            } else if g >= before {
                fresh.push(g);
            }
            self.describe(g, |d| d.free_blocks(left));
            if g >= before && !sums {
                let mut map = vec![0; size];
                super::maps::fill(&mut map, ipg..size * 8);
                first.entry(group.inode_map).or_insert(map);
            }
        }
        let free_inodes = (0..self.count()).map(|g| self.group(g).free_inodes).sum();
        self.free_in_all(free);
        put32(&mut self.disk.sb, 16, free_inodes);
        put(&mut self.disk.sb, 58, state);
        self.stamp();
        if self.disk.has_sums() {
            let sum = superblock_sum(&self.disk.sb);
            put32(&mut self.disk.sb, 1020, sum);
        }

        let mut whole = self.table.clone();
        whole.extend(rest);
        whole.resize(whole.len().next_multiple_of(size), 0);
        let each = size / desc;
        let descriptors = |disk: &Disk, g: usize| {
            let copies = disk.copies(g);
            let (first, count) = copies.descriptors.unwrap_or_default();
            let i = if copies.single { g / each } else { 0 };
            (0..count)
                .map(|k| {
                    (
                        first + k,
                        whole[(i + k) * size..(i + k + 1) * size].to_vec(),
                    )
                })
                .collect::<Vec<_>>()
        };
        let (mut second, mut third) = (BTreeMap::new(), BTreeMap::new());
        for g in (0..before.min(self.count())).rev() {
            // The descriptors that count are in the first group, or in that of a meta
            // group, and the others are copies.
            let leads = g == 0 || self.disk.copies(g).single && g % each == 0;
            let blocks = descriptors(&self.disk, g);
            if leads {
                third.extend(blocks);
            } else {
                second.extend(blocks);
            }
            if g > 0 {
                second.extend(self.copy_of_superblock(g));
            }
        }
        if self.log.is_some() {
            let written = [&first, &second, &third, &last];
            let mut runs: Vec<_> = blank
                .iter()
                .map(|&table| table..table + self.disk.table)
                .collect();
            for &g in &fresh {
                let map = self.group(g).block_map;
                let copies = copies(&self.disk, g);
                runs.extend(copies.into_iter().chain([map..map + 1]));
            }
            runs.extend(
                written
                    .into_iter()
                    .flat_map(|all| all.keys().map(|&n| n..n + 1)),
            );
            self.keep(runs)?;
        }
        let now = std::mem::replace(&mut self.disk.sb, marked);
        self.write_marked()?;
        self.disk.sb = now;
        let groups = self.count().saturating_sub(before);
        let mut bar = Bar::new(out, order.bars, 1, "Extending the inode table", groups)?;
        let zeros = vec![0; size * self.disk.table.min((1 << 20) / size)];
        for table in blank {
            let end = (table + self.disk.table) * size;
            for at in (table * size..end).step_by(zeros.len()) {
                write(self.f, at, &zeros[..zeros.len().min(end - at)])?;
            }
        }
        for g in fresh {
            if self.group(g).flags & BLOCKS_UNUSED == 0 {
                let mut map = used.map(g, size);
                super::maps::fill(&mut map, self.clusters(g)..size * 8);
                write(self.f, self.group(g).block_map * size, &map)?;
            }
            let copy = self.copy_of_superblock(g);
            for (at, block) in descriptors(&self.disk, g).into_iter().chain(copy) {
                write(self.f, at * size, &block)?;
            }
            bar.at(g + 1 - before)?;
        }
        let [first, second, third, last] =
            [first, second, third, last].map(|blocks| blocks.into_iter().collect::<Vec<_>>());
        let mut held = Vec::new();
        if switch.is_empty() {
            self.write_blocks(first)?;
            self.write_blocks(second)?;
            self.write_blocks(third)?;
            settle(self.f)?;
            self.write_marked()?;
        } else {
            // Until then even the copies are those of the old volume.
            held = self.begin_switch(switch, &Numbers::new())?;
            self.write_backups()?;
            self.write_blocks(first)?;
            self.write_leaders()?;
        }
        self.write_blocks(last)?;
        self.write_superblock()?;
        settle(self.f)?;
        self.write_blocks(held)?;
        // What an undo file brings back needs the place where it was.
        if regular && self.disk.blocks < old && self.log.is_none() {
            set_length(self.f, self.disk.blocks * size)?;
            settle(self.f)?;
        }
        Ok(())
    }
    /// Write all inodes with more room behind each to the places where they go. The old ones
    /// count until the superblock says otherwise.
    fn widen_inodes(&mut self, new: &Disk, plan: &Plan) -> Result<()> {
        let (from, to) = (self.disk.inode_bytes(), new.inode_bytes());
        let (size, ipg) = (self.disk.size, self.disk.ipg);
        self.write_marked()?;
        let mut old = Vec::new();
        for g in 0..self.count() {
            let (table, place) = (self.group(g).table, plan.places[g][2]);
            self.keep([place..place + new.table])?;
            for at in (0..self.disk.table).step_by(64) {
                let count = 64.min(self.disk.table - at);
                self.run_into(table + at, count, &mut old)?;
                let mut wide = vec![0; count * size / from * to];
                let first = g * ipg + at * size / from + 1;
                for (i, inode) in old.chunks_exact(from).enumerate() {
                    if inode.iter().all(|&b| b == 0) {
                        continue;
                    }
                    let inode_now = &mut wide[i * to..(i + 1) * to];
                    inode_now[..from].copy_from_slice(inode);
                    if self.disk.has_sums() {
                        let sum = inode_sum(self.disk.seed, first + i, inode_now);
                        put(inode_now, 0x7c, sum & 0xffff);
                        if word(inode_now, 128) >= 4 {
                            put(inode_now, 0x82, sum >> 16);
                        }
                    }
                }
                // The inodes of a group may leave the last block with room.
                let start = at * size / from * to;
                wide.truncate(new.table * size - start);
                write(self.f, place * size + start, &wide)?;
            }
        }
        settle(self.f)
    }
    fn bitmap_sum(&self, map: &[u8], bytes: usize) -> usize {
        if self.disk.has_sums() {
            crate::crc::crc32c(self.disk.seed, &map[..bytes]) as usize
        } else {
            0
        }
    }
    /// The block of a group that holds a copy of the superblock, if there is one.
    pub(super) fn copy_of_superblock(&self, g: usize) -> Option<(usize, Vec<u8>)> {
        let at = self.disk.copies(g).superblock?;
        let mut copy = self.disk.sb.clone();
        // Only the superblock in use says that the volume is clean.
        let state = word(&copy, 58) & !1;
        put(&mut copy, 58, state);
        put(&mut copy, 90, g.min(65535));
        if self.disk.has_sums() {
            let sum = superblock_sum(&copy);
            put32(&mut copy, 1020, sum);
        }
        copy.resize(self.disk.size, 0);
        Some((at, copy))
    }
}
/// Which blocks of a volume are in use once it has its new size, and where each group
/// has its bitmaps and its inodes.
fn occupied(disk: &Disk, plan: &Plan) -> Result<(Blocks, Vec<[usize; 3]>)> {
    let mut used = Blocks::none(&disk);
    for range in plan.held.within(disk.first..disk.blocks) {
        used.claim(range.start, range.len(), |_| {});
    }
    // What the volume needs can share clusters, but not with files.
    let mut each = Blocks::new(disk.first, disk.per, disk.count, 1);
    let mut all = Vec::new();
    for g in 0..disk.count {
        let own = copies(disk, g);
        let places = plan.places.get(g).copied().unwrap_or_else(|| {
            let span = disk.span(g);
            let start = own.iter().map(|range| range.end).max();
            let start = start.unwrap_or(span.start);
            let stride = word(&disk.sb, 0x164);
            if stride == 0 {
                return [start, start + 1, start + 2];
            }
            // On an array the bitmaps come after the inodes, in another place for each
            // disk.
            let (table, maps) = (start, start + disk.table);
            let maps = maps + stride * g % span.end.saturating_sub(maps + 1).max(1);
            [maps, maps + 1, table]
        });
        let [block_map, inode_map, table] = places;
        let more = [(block_map, 1), (inode_map, 1), (table, disk.table)];
        let more = more.map(|(at, count)| at..at + count);
        for range in own.into_iter().chain(more) {
            claim(&mut each, range.clone())?;
            if disk.ratio == 1 {
                claim(&mut used, range)?;
            } else if !plan.held.within(range).is_empty() {
                return Err(TWICE.into());
            }
        }
        all.push(places);
    }
    if disk.ratio > 1 {
        for range in each.within(disk.first..disk.blocks) {
            used.claim(range.start, range.len(), |_| {});
        }
    }
    Ok((used, all))
}

/// Visit the runs of bits with one value.
fn runs(map: &[u8], end: usize, value: bool, mut visit: impl FnMut(Range<usize>)) {
    let mut at = super::maps::seek(map, 0, end, value);
    while at < end {
        let next = super::maps::seek(map, at, end, !value);
        visit(at..next);
        at = super::maps::seek(map, next, end, value);
    }
}
fn claim(blocks: &mut Blocks, range: Range<usize>) -> Result<()> {
    let mut twice = false;
    blocks.claim(range.start, range.len(), |_| twice = true);
    if twice {
        return Err(TWICE.into());
    }
    Ok(())
}
/// Have a file use other blocks than before.
fn change(held: &mut Blocks, [before, after]: [Vec<Range<usize>>; 2]) -> Result<()> {
    before.into_iter().for_each(|range| held.remove(range));
    after.into_iter().try_for_each(|range| claim(held, range))
}
