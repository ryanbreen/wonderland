//! Blocks that more than one thing uses, and lists of blocks that are damaged.
//! Each file gets a copy of what it shares, and a list is made again from what
//! could be read of it: a tree of extents or blocks of pointers, as the
//! kernel.org ext4 documentation describes them.
use super::super::files::has_extents;
use super::super::header::date;
use super::super::layout::SHARED_BLOCKS;

use super::super::*;
use super::maps::{Blocks, KIND, USED};
use super::volume::Volume;
use super::{Halt, Mode, Problem};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

/// The most blocks of an extent. More stand for one that was never written.
const LONGEST: usize = 0x8000;

/// Blocks that follow each other, in the order in which an inode leads to them.
#[derive(Clone, Copy)]
pub(super) struct Part {
    /// Which block of the file the first is, or nothing for one that leads to
    /// others.
    pub first: Option<usize>,
    pub block: usize,
    pub count: usize,
    pub unwritten: bool,
    /// Of one that leads to others: through how many steps to the data, and which
    /// block of the file is the first behind it.
    pub leads: Option<(usize, usize)>,
}
/// The last cluster of a file, and the part of the disk where that is. Blocks of a file
/// have the same place in their cluster as in the file, so that one cluster holds what
/// follows as well.
#[derive(Clone, Copy, Default)]
pub(super) struct Last(Option<(usize, usize)>);
impl Last {
    /// Go on with blocks of the file. The answer is what they take that the ones before
    /// them did not have, with all of the clusters, and whether they lie as they should.
    pub fn lead(
        &mut self,
        disk: &Disk,
        first: usize,
        block: usize,
        count: usize,
    ) -> (Range<usize>, bool) {
        let ratio = disk.ratio;
        if ratio == 1 {
            return (block..block + count, true);
        }
        let at = block - disk.first;
        let (part, cluster) = (first / ratio, at / ratio);
        let (same, fits) = match self.0 {
            Some((before, there)) if before == part => (there == cluster, there == cluster),
            _ => (false, true),
        };
        self.0 = Some(((first + count - 1) / ratio, (at + count - 1) / ratio));
        let start = (cluster + usize::from(same)) * ratio;
        let end = (at + count).next_multiple_of(ratio).max(start);
        let fits = fits && first % ratio == at % ratio;
        (disk.first + start..disk.first + end, fits)
    }
}
/// An inode with blocks that something else uses too.
struct Claimant {
    n: usize,
    shared: Vec<Range<usize>>,
    /// How many of its clusters have such blocks.
    count: usize,
    /// How it is called in a question.
    name: String,
}
/// Blocks that the same inodes use.
struct Segment {
    range: Range<usize>,
    /// How many times files still lead to it that can have a copy.
    left: usize,
    /// Something that stays where it is uses it as well.
    fixed: bool,
    /// The filesystem itself does.
    own: bool,
    users: Vec<usize>,
}
impl Segment {
    fn is_shared(&self) -> bool {
        self.left + usize::from(self.fixed) > 1
    }
}
fn overlaps(segments: &[Segment], range: &Range<usize>) -> Range<usize> {
    let from = segments.partition_point(|s| s.range.end <= range.start);
    from..from + segments[from..].partition_point(|s| s.range.start < range.end)
}
/// Cut what inodes use, and what the filesystem needs of that, into segments.
fn cut(claims: &[(usize, Range<usize>)], own: &super::maps::Blocks) -> Vec<Segment> {
    let mut edges: Vec<usize> = claims.iter().flat_map(|(_, r)| [r.start, r.end]).collect();
    let mut held = Vec::new();
    for (_, range) in claims {
        held.extend(own.within(range.clone()));
    }
    edges.extend(held.iter().flat_map(|r| [r.start, r.end]));
    edges.sort_unstable();
    edges.dedup();
    let mut segments: Vec<_> = edges
        .windows(2)
        .map(|pair| Segment {
            range: pair[0]..pair[1],
            left: 0,
            fixed: false,
            own: false,
            users: Vec::new(),
        })
        .collect();
    for (user, range) in claims {
        for segment in overlaps(&segments, range) {
            let segment = &mut segments[segment];
            if segment.users.last() != Some(user) {
                segment.users.push(*user);
            }
        }
    }
    // Between two of them can be blocks that only one inode uses.
    segments.retain(|segment| !segment.users.is_empty());
    for range in held {
        for segment in overlaps(&segments, &range) {
            segments[segment].fixed = true;
            segments[segment].own = true;
        }
    }
    segments
}

impl Volume<'_> {
    /// Make the damaged lists of blocks again, and give each file blocks of its
    /// own.
    pub fn settle_blocks(&mut self) -> Result<()> {
        if self.listed.is_some() && !self.tally.hidden {
            self.list_damaged()?;
            self.redo = true;
        }
        for n in std::mem::take(&mut self.mend) {
            let parts = self.parts(n)?;
            let mut pool = Vec::new();
            let mut data = Vec::new();
            for part in parts {
                match part.first {
                    Some(_) => data.push(part),
                    None if !self.twice.has(part.block) => pool.push(part),
                    None => {}
                }
            }
            let mut moved = false;
            if self.nodes.state(n) & KIND == 2 {
                let mut next = 0;
                for part in &mut data {
                    moved |= part.first.replace(next) != Some(next);
                    next += part.count;
                }
            }
            if moved {
                // No block of pointers is what it was.
                pool.iter_mut().for_each(|part| part.leads = None);
            }
            // Which blocks are free is not known while something is hidden.
            self.remake(n, &data, pool, !self.tally.hidden)?;
            let inode = self.inode(n)?;
            if moved && self.is_indexed(&inode) {
                let text = format!("Problem in HTREE directory inode {n}: its blocks moved");
                self.unindex(n, text)?;
            }
            self.redo = true;
        }
        for n in std::mem::take(&mut self.mapped) {
            if !self.tally.hidden && self.convert_file(n)? {
                self.redo = true;
            }
        }
        if self.tally.hidden && !self.looks() {
            self.redo = false;
            return Ok(());
        }
        self.claimed_twice()
    }
    /// How many blocks nothing uses.
    pub fn room(&self) -> usize {
        if let Some(free) = &self.free {
            return free.left;
        }
        self.disk.blocks - self.disk.first - self.blocks.len()
    }
    /// The room for work that can be left undone, which leaves alone the free blocks
    /// that hold what an interrupted check needs.
    pub fn spare_room(&self) -> usize {
        self.room().saturating_sub(self.spared.len())
    }
    /// End the check because there is no room for copies.
    fn no_room(&mut self, need: usize) -> Result<Error> {
        let free = self.room();
        if self.free.is_some() {
            return Ok(Error::other(Halt::Stopped));
        }
        if self.replaced.is_some() {
            // Only the change that was asked for by hand is given up.
            let text = "Could not allocate block in ext2 filesystem ";
            return Ok(Error::other(text));
        }
        self.forget();
        self.tally.errors = true;
        self.say(&format!(
            "The copies need {need} blocks, and {free} are free, so nothing is changed."
        ))?;
        Ok(Error::other(Halt::Stopped))
    }
    /// Take blocks that nothing uses, as many as follow each other and are asked
    /// for.
    pub fn fresh(&mut self, want: usize) -> Result<Range<usize>> {
        self.fresh_below(self.disk.blocks, want)
    }
    /// The same for what has only 32 bits for the number of a block.
    pub fn fresh_low(&mut self, want: usize) -> Result<Range<usize>> {
        self.fresh_below(self.disk.blocks.min(1 << 32), want)
    }
    fn fresh_below(&mut self, end: usize, want: usize) -> Result<Range<usize>> {
        if let Some(free) = &mut self.free {
            let Some(found) = free.take(end, want) else {
                return Err(self.no_room(want)?);
            };
            self.taken.claim(found.start, found.len(), |_| {});
            return Ok(found);
        }
        // What a list of blocks had on the disk that is made again counts until the inode
        // leads to the new one.
        let spared = Some(&self.spared).filter(|spared| spared.len() > 0);
        let mut found = self.blocks.gap(spared, self.near, end, want);
        if found.is_none() && spared.is_some() {
            found = self.blocks.gap(None, self.near, end, want);
        }
        let Some(found) = found else {
            return Err(self.no_room(want)?);
        };
        self.blocks.claim(found.start, found.len(), |_| {});
        self.taken.claim(found.start, found.len(), |_| {});
        // A name that is not yet read can still lead to more that is in use.
        self.doubtful |= !self.counted;
        self.near = found.end;
        self.enter(found.clone(), true)?;
        Ok(found)
    }
    /// The blocks that each part of a file takes, with all of its clusters. Those of a
    /// cluster that the one before it has as well are there once.
    pub fn spans(&self, parts: &[Part]) -> Vec<Range<usize>> {
        let mut last = Last::default();
        let span = |part: &Part| match part.first {
            Some(first) => last.lead(&self.disk, first, part.block, part.count).0,
            None => Last::default().lead(&self.disk, 0, part.block, 1).0,
        };
        parts.iter().map(span).collect()
    }
    /// How many blocks parts of a file take, with all of their clusters.
    pub fn taken_by(&self, parts: impl IntoIterator<Item = Part>) -> usize {
        let parts: Vec<_> = parts.into_iter().collect();
        self.spans(&parts).iter().map(Range::len).sum()
    }
    /// How many blocks are needed for so many of data, and so many that lead to them.
    pub fn needed(&self, data: usize, lists: usize) -> usize {
        data.next_multiple_of(self.disk.ratio) + lists * self.disk.ratio
    }
    /// Give back a block that nothing uses any more, with its cluster.
    pub fn release(&mut self, at: usize) -> Result<()> {
        if self.disk.ratio > 1 && !self.blocks.has(at) {
            return Ok(());
        }
        self.blocks.release(at);
        self.enter(at..at + 1, false)
    }
    /// What an inode leads to, without what is damaged.
    fn parts(&mut self, n: usize) -> Result<Vec<Part>> {
        let inode = self.inode(n)?;
        self.lead(n, &inode)
    }
    /// Have blocks hold what others hold now.
    pub fn copy(&mut self, from: usize, to: usize, count: usize) {
        let mut at = 0;
        let mut runs = Vec::new();
        while at < count {
            let first = self.disk.origin(from + at);
            let next = (1..count - at).find(|&i| self.disk.origin(from + at + i) != first + i);
            let run = next.unwrap_or(count - at);
            runs.push((to + at, (first, run)));
            at += run;
        }
        self.disk.copied.extend(runs);
        for at in to..to + count {
            self.disk.staged.remove(&at);
        }
        let edits: Vec<_> = self
            .disk
            .staged
            .range(from..from + count)
            .map(|(&n, block)| (n - from + to, block.clone()))
            .collect();
        self.disk.staged.extend(edits);
    }

    /// List the inodes that use blocks which something else uses too, and give
    /// each of them a copy.
    fn claimed_twice(&mut self) -> Result<()> {
        if self.disk.restrict() & SHARED_BLOCKS != 0 && !self.unshare {
            // Files may share theirs, but not those of the filesystem.
            let mut wrong = Blocks::none(&self.disk);
            for run in self.twice.within(self.disk.first..self.disk.blocks) {
                for own in self.fixed.within(run) {
                    wrong.claim(own.start, own.len(), |_| {});
                }
            }
            self.twice = wrong;
        }
        if self.twice.len() == 0 {
            return Ok(());
        }
        let mut claimants: Vec<Claimant> = Vec::new();
        let mut claims = Vec::new();
        // The blocks that a file can have a copy of, and those that it keeps.
        let (mut loose, mut kept) = (Vec::new(), Vec::new());
        for g in 0..self.count() {
            for i in 0..self.nodes.known(g) {
                let n = g * self.disk.ipg + i + 1;
                let state = self.nodes.state(n);
                if state & USED == 0 && !(n == 1 && self.census.bad > 0) {
                    continue;
                }
                let inode = self.inode(n)?;
                // What is said of it, and the clusters which that is about.
                let (mut shared, mut whole) = (Vec::new(), Vec::new());
                // A pipe or a device can have attributes as well.
                if let Some(at) = self.attributes_at(&inode) {
                    shared.extend(self.twice.within(at..at + 1));
                    let at = self.cluster(at);
                    whole.extend(self.twice.within(at..at + self.disk.ratio));
                }
                let mut fixed = whole.len();
                let parts = self.lead(n, &inode)?;
                for (part, span) in parts.iter().zip(self.spans(&parts)) {
                    shared.extend(self.twice.within(part.block..part.block + part.count));
                    whole.extend(self.twice.within(span));
                }
                if shared.is_empty() {
                    continue;
                }
                let user = claimants.len();
                if self.disk.ratio > 1 {
                    // Each cluster stays or goes on its own.
                    let ratio = self.disk.ratio;
                    fixed = whole[..fixed].iter().map(|r| r.len() / ratio).sum();
                    whole = whole
                        .into_iter()
                        .flat_map(|r| r.step_by(ratio))
                        .map(|at| at..at + ratio)
                        .collect();
                }
                claims.extend(whole.iter().map(|range| (user, range.clone())));
                if is_kept(n) {
                    fixed = whole.len();
                }
                kept.extend(whole[..fixed].iter().cloned());
                loose.extend(whole[fixed..].iter().cloned());
                claimants.push(Claimant {
                    n,
                    shared,
                    count: whole.iter().map(Range::len).sum::<usize>() / self.disk.ratio,
                    name: String::new(),
                });
            }
        }
        let mut segments = cut(&claims, &self.fixed);
        for range in &loose {
            for i in overlaps(&segments, range) {
                segments[i].left += 1;
            }
        }
        for range in &kept {
            for i in overlaps(&segments, range) {
                segments[i].fixed = true;
            }
        }
        // A list of blocks that was made again may have left the only other user.
        if !segments.iter().any(Segment::is_shared) && self.crooked.is_empty() {
            return Ok(());
        }
        let quiet = self.mode == Mode::Preen;
        if quiet {
            self.told("Duplicate or bad block in use!")?;
        } else {
            self.say(
                "\nRunning additional passes to resolve blocks claimed by more than one inode...",
            )?;
            self.say("Pass 1B: Rescanning for multiply-claimed blocks")?;
        }
        for claimant in claimants.iter().filter(|c| c.n != 1) {
            let text = format!("Multiply-claimed block(s) in inode {}:", claimant.n);
            let text = listed(text, &claimant.shared);
            self.told(&text)?;
        }
        if !quiet {
            self.say("Pass 1C: Scanning directories for inodes with multiply-claimed blocks")?;
        }
        let names = self.whereabouts(claimants.iter().map(|c| c.n).collect())?;
        for claimant in &mut claimants {
            claimant.name = self.introduce(claimant.n, &names)?;
        }
        if !quiet {
            self.say("Pass 1D: Reconciling multiply-claimed blocks")?;
        }
        let files = claimants
            .iter()
            .filter(|c| c.n >= self.first_inode())
            .count();
        let text = format!("(There are {files} inodes containing multiply-claimed blocks.)\n");
        self.told(&text)?;
        let need: usize = segments
            .iter()
            .filter(|s| s.is_shared())
            .map(|s| s.range.len() * (s.left - usize::from(!s.fixed)))
            .chain(self.crooked.values().copied())
            .sum();
        if need > self.room() && !self.looks() && !quiet {
            return Err(self.no_room(need)?);
        }
        if self.unshare && self.looks() {
            // It is asked whether there is room.
            if need > self.room() {
                self.no_room(need)?;
            }
            return Ok(());
        }
        self.owed = need;
        for user in 0..claimants.len() {
            self.reconcile(&claimants, user, &mut segments)?;
        }
        Ok(())
    }
    /// Ask what becomes of the blocks that one file shares.
    fn reconcile(
        &mut self,
        claimants: &[Claimant],
        user: usize,
        segments: &mut [Segment],
    ) -> Result<()> {
        let Claimant {
            n,
            shared,
            count,
            name,
        } = &claimants[user];
        if is_kept(*n) {
            return Ok(());
        }
        let (mut others, mut own) = (BTreeSet::<usize>::new(), false);
        for range in shared {
            for segment in &segments[overlaps(segments, range)] {
                others.extend(segment.users.iter().filter(|&&other| other != user));
                own |= segment.own;
            }
        }
        let mut text = format!(
            "File {name} \n  has {count} multiply-claimed block(s), shared with {} file(s):",
            others.len() + usize::from(own)
        );
        self.told(&text)?;
        if own {
            text = "\t<filesystem metadata>".into();
            self.told(&text)?;
        }
        for other in others.into_iter().rev() {
            text = format!("\t{}", claimants[other].name);
            self.told(&text)?;
        }
        let parts = self.parts(*n)?;
        let mut open = parts.iter().any(|part| {
            let range = part.block..part.block + part.count;
            segments[overlaps(segments, &range)]
                .iter()
                .any(Segment::is_shared)
        });
        open |= self.crooked.contains_key(n);
        if !open {
            return self.told("Multiply-claimed blocks already reassigned or cloned.\n");
        }
        if self.unshare || self.ask(Problem::new("").after("").clone_blocks().stop())? {
            let Some(lost) = self.unreadable(&parts, segments)? else {
                self.tally.hidden = true;
                return Ok(());
            };
            return self.give_copies(*n, parts, segments, &lost);
        }
        if self.ask(Problem::new("").after("").verb("Delete file", "DELETED"))? {
            self.edit_inode(*n, |inode| put(inode, 26, 0))?;
            let time = self.time;
            self.edit_inode(*n, |inode| put32(inode, 20, time))?;
            for span in self.spans(&parts) {
                for i in overlaps(segments, &span) {
                    segments[i].left -= 1;
                }
            }
            self.redo = true;
            open = false;
        }
        self.tally.hidden |= open;
        Ok(())
    }
    /// Find the blocks that a file gets a copy of and that the device cannot read,
    /// so that zeros take their place. Nothing means that this is not wanted.
    fn unreadable(
        &mut self,
        parts: &[Part],
        segments: &[Segment],
    ) -> Result<Option<BTreeSet<usize>>> {
        let most = (1 << 20) / self.disk.size;
        let mut lost = BTreeSet::new();
        for part in parts
            .iter()
            .filter(|part| part.first.is_some() && !part.unwritten)
        {
            let range = part.block..part.block + part.count;
            for segment in &segments[overlaps(segments, &range)] {
                if !segment.is_shared() {
                    continue;
                }
                let Range { start, end } = segment.range;
                for at in (start..end).step_by(most) {
                    let end = end.min(at + most);
                    if self.run(at, end - at).is_ok() {
                        continue;
                    }
                    for at in at..end {
                        let Err(e) = self.block(at) else {
                            continue;
                        };
                        let text = format!("Error reading block {at} ({}).", reason(&e));
                        let problem = Problem::new(text).verb("Ignore error", "IGNORED").stop();
                        if !self.ask(problem)? {
                            return Ok(None);
                        }
                        lost.insert(at);
                    }
                }
            }
        }
        Ok(Some(lost))
    }
    /// Lead a file to copies of the blocks that something else still uses. Those that
    /// are lost become zeros.
    fn give_copies(
        &mut self,
        n: usize,
        parts: Vec<Part>,
        segments: &mut [Segment],
        lost: &BTreeSet<usize>,
    ) -> Result<()> {
        let extents = has_extents(&self.inode(n)?);
        let g = (n - 1) / self.disk.ipg;
        self.near = self.disk.span(g).start;
        if self.disk.ratio > 1 {
            let ratio = self.disk.ratio;
            let (data, pool) = self.relocate(extents, &parts, lost, |at| {
                let found = overlaps(segments, &(at..at + ratio));
                let next = segments
                    .get(found.end)
                    .map_or(usize::MAX, |s| s.range.start);
                let shared = segments[found.clone()].iter().any(Segment::is_shared);
                segments[found].iter_mut().for_each(|s| s.left -= 1);
                (shared, next)
            })?;
            return self.lead_to(n, &data, pool);
        }
        let (mut pool, mut data) = (Vec::new(), Vec::new());
        for part in parts {
            let end = part.block + part.count;
            let found = overlaps(segments, &(part.block..end));
            let Some(first) = part.first else {
                let mut own = true;
                for segment in &mut segments[found] {
                    own = !segment.is_shared();
                    segment.left -= 1;
                }
                if own {
                    pool.push(part);
                }
                continue;
            };
            let mut at = part.block;
            let mut keep = |from: usize, block: usize, count: usize| {
                if count > 0 {
                    data.push(Part {
                        first: Some(first + from - part.block),
                        block,
                        count,
                        ..part
                    });
                }
            };
            for i in found {
                let Range { start, end } = segments[i].range;
                let shared = segments[i].is_shared();
                segments[i].left -= 1;
                if !shared {
                    continue;
                }
                keep(at, at, start - at);
                at = start;
                while at < end {
                    let copy = if extents {
                        self.fresh(end - at)?
                    } else {
                        self.fresh_low(end - at)?
                    };
                    self.owed = self.owed.saturating_sub(copy.len());
                    if !part.unwritten {
                        self.copy_most(at, copy.start, copy.len(), lost);
                    }
                    keep(at, copy.start, copy.len());
                    at += copy.len();
                }
            }
            keep(at, at, end - at);
        }
        self.lead_to(n, &data, pool)
    }
    fn lead_to(&mut self, n: usize, data: &[Part], pool: Vec<Part>) -> Result<()> {
        self.remake(n, data, pool, true)?;
        self.redo = true;
        self.in_pieces.get_or_insert(self.fragmented);
        Ok(())
    }
    /// Copy blocks, with zeros for those that are lost.
    fn copy_most(&mut self, at: usize, to: usize, count: usize, lost: &BTreeSet<usize>) {
        let mut from = at;
        for &gone in lost.range(at..at + count).chain([&(at + count)]) {
            if from < gone {
                self.copy(from, to + from - at, gone - from);
            }
            if gone < at + count {
                let zeros = vec![0; self.disk.size];
                self.stage(to + gone - at, zeros);
            }
            from = gone + 1;
        }
    }
    /// The first block of the cluster that has a block.
    pub fn cluster(&self, at: usize) -> usize {
        at - (at - self.disk.first) % self.disk.ratio
    }
    /// Lead a file to other clusters, for the parts of it that `moves` says that of: the
    /// part of a file that is as long as a cluster has one of the disk, and its blocks have
    /// the same places in both. `moves` is given the first block of each cluster that the
    /// file has, and says as well before which block it has to be asked again. The answer is
    /// where the file lies then, with the blocks that led to it and can still do so.
    pub fn relocate(
        &mut self,
        extents: bool,
        parts: &[Part],
        lost: &BTreeSet<usize>,
        mut moves: impl FnMut(usize) -> (bool, usize),
    ) -> Result<(Vec<Part>, Vec<Part>)> {
        let ratio = self.disk.ratio;
        let (mut pool, mut data) = (Vec::new(), Vec::new());
        // Which part of the file the last blocks are of, and the first blocks of the
        // clusters that it had and has.
        let mut last: Option<(usize, usize, usize)> = None;
        for part in parts {
            let Some(first) = part.first else {
                if !moves(self.cluster(part.block)).0 {
                    pool.push(*part);
                }
                continue;
            };
            let mut done = 0;
            while done < part.count {
                let (place, block) = (first + done, part.block + done);
                let (step, off) = (place / ratio, place % ratio);
                let from = self.cluster(block);
                let known = last.filter(|last| last.0 == step);
                let mut count = ratio - off.max(block - from);
                let asked = known.is_none_or(|(_, before, _)| before != from);
                // Where a part does not lie as it should, one cluster of the disk has blocks of
                // two of the file, and all of them move.
                let again = done > 0 && last.is_some_and(|(_, before, _)| before == from);
                let (shared, end) = match (asked, again) {
                    (true, false) => moves(from),
                    (_, again) => (again, 0),
                };
                let to = match known {
                    Some((_, _, to)) => to,
                    None if !shared && block - from == off => {
                        // As many as nothing else has can stay.
                        count = count.max(end.saturating_sub(block));
                        from
                    }
                    None => {
                        let new = if extents {
                            self.fresh(ratio)?
                        } else {
                            self.fresh_low(ratio)?
                        };
                        self.owed = self.owed.saturating_sub(ratio);
                        new.start
                    }
                };
                let count = count.min(part.count - done);
                if to + off != block && !part.unwritten {
                    self.copy_most(block, to + off, count, lost);
                }
                data.push(Part {
                    first: Some(place),
                    block: to + off,
                    count,
                    ..*part
                });
                done += count;
                // The last of more than one cluster are those that stay.
                let end = (off + count - 1) / ratio;
                last = Some((step + end, from + end * ratio, to + end * ratio));
            }
        }
        Ok((data, pool))
    }

    /// Make the list of the blocks of a file again. What leads to them goes to free
    /// blocks if `more` may be taken, so that the old list is whole until the inode
    /// leads to the new one. A block of `pool` that leads to the same part of the file
    /// as before is written in its place, and any other only if none is free. Without
    /// room for that nothing is changed. The answer is what was left of the pool.
    pub fn remake(
        &mut self,
        n: usize,
        data: &[Part],
        pool: Vec<Part>,
        more: bool,
    ) -> Result<Vec<usize>> {
        let mut inode = self.inode(n)?;
        let blocks = self.taken_by(data.iter().copied());
        let own = usize::from(self.attributes_at(&inode).is_some()) * self.disk.ratio
            + self.values_of(&inode).1;
        let mut pool = Pool {
            rest: pool
                .iter()
                .filter(|part| part.leads.is_none())
                .map(|part| part.block)
                .collect(),
            known: pool
                .iter()
                .filter_map(|part| Some((part.leads?, part.block)))
                .collect(),
        };
        let mut taken = 0;
        if has_extents(&inode) {
            let extents = joined(data);
            let mut level: Vec<[u8; 12]> = extents.iter().map(leaf).collect();
            let (room, mut depth) = ((self.disk.size - 12) / 12, 0usize);
            let seed = self.seed(n, &inode);
            // All nodes that are needed, before any of them is written.
            let (mut nodes, mut count) = (0, level.len());
            while count > 4 {
                count = count.div_ceil(room);
                nodes += count;
            }
            // The only one is written at once, and any others change together.
            let only = pool.known.first_key_value().map(|(&place, _)| place);
            let only = only.filter(|_| nodes == 1 && pool.known.len() == 1);
            if nodes > 0 && only.is_none() && !more {
                return Ok(Vec::new());
            }
            while level.len() > 4 {
                let mut above = Vec::new();
                for entries in level.chunks(room) {
                    let at = self.next_node(&mut pool, only, false)?;
                    taken += 1;
                    let mut node = vec![0; self.disk.size];
                    fill(&mut node, entries, room, depth);
                    self.stage_node(at, node, seed);
                    let mut index = [0; 12];
                    index[..4].copy_from_slice(&entries[0][..4]);
                    put32(&mut index, 4, at & 0xffff_ffff);
                    put(&mut index, 8, at >> 32);
                    above.push(index);
                }
                level = above;
                depth += 1;
            }
            fill(&mut inode[40..100], &level, 4, depth);
        } else {
            let per = self.disk.size / 4;
            let mut runs: Vec<_> = data.iter().filter(|part| part.first.is_some()).collect();
            runs.sort_unstable_by_key(|part| part.first);
            let mut first = 0;
            let mut places = Vec::new();
            let mut lists = Vec::new();
            for i in 0usize..15 {
                let depth = i.saturating_sub(11);
                find_lists(&runs, per, depth, first, &mut lists);
                places.push((depth, first));
                first += per.pow(depth as u32);
            }
            taken = lists.len();
            if !more && lists.iter().any(|list| !pool.known.contains_key(list)) {
                return Ok(Vec::new());
            }
            for (i, (depth, first)) in places.into_iter().enumerate() {
                let at = self.pointers(&runs, depth, first, &mut pool)?;
                put32(&mut inode, 40 + 4 * i, at);
            }
        }
        self.hold(&mut inode, blocks + taken * self.disk.ratio + own);
        if n == 8 && self.disk.sb[0xfd] == 1 {
            // The superblock knows where the journal lies as well.
            self.disk.sb[0x10c..0x10c + 60].copy_from_slice(&inode[40..100]);
        }
        self.stage_inode(n, inode)?;
        let left: Vec<_> = pool.known.into_values().chain(pool.rest).collect();
        for &at in &left {
            self.spared.claim(at, 1, |_| {});
        }
        Ok(left)
    }
    /// A block for what leads to others: the one that did so before, a free one if
    /// the copies do not need it, or else one of the old ones.
    fn next_node(
        &mut self,
        pool: &mut Pool,
        place: Option<(usize, usize)>,
        low: bool,
    ) -> Result<usize> {
        if let Some(at) = place.and_then(|place| pool.known.remove(&place)) {
            return Ok(at);
        }
        if self.free.is_none() && self.room() <= self.owed {
            let old = pool.rest.pop();
            if let Some(at) = old.or_else(|| pool.known.pop_last().map(|(_, at)| at)) {
                return Ok(at);
            }
        }
        let found = if low {
            self.fresh_low(1)?
        } else {
            self.fresh(1)?
        };
        Ok(found.start)
    }
    /// The number that leads to the blocks from `first` on, through so many steps.
    fn pointers(
        &mut self,
        runs: &[&Part],
        depth: usize,
        first: usize,
        pool: &mut Pool,
    ) -> Result<usize> {
        let per = self.disk.size / 4;
        let runs = among(runs, first..first + per.pow(depth as u32));
        let Some(run) = runs.first() else {
            return Ok(0);
        };
        if depth == 0 {
            return Ok(run.block + first - run.first.unwrap_or(first));
        }
        let at = self.next_node(pool, Some((depth, first)), true)?;
        let span = per.pow(depth as u32 - 1);
        let mut list = vec![0; self.disk.size];
        for i in 0..per {
            let next = self.pointers(runs, depth - 1, first + i * span, pool)?;
            put32(&mut list, 4 * i, next);
        }
        self.stage(at, list);
        Ok(at)
    }

    /// The names of inodes, by the first directory that has one.
    fn whereabouts(&mut self, mut sought: BTreeSet<usize>) -> Result<BTreeMap<usize, String>> {
        let mut names = BTreeMap::new();
        if sought.remove(&2) {
            names.insert(2, "/".to_owned());
        }
        for i in 0..self.folders.len() {
            let dir = self.folders[i].node;
            let mut found = Vec::new();
            self.scan(dir, |entry| {
                if !matches!(&entry.name[..], b"." | b"..") && sought.remove(&entry.inode) {
                    found.push((entry.inode, super::visible(&entry.name)));
                }
                sought.is_empty().then_some(())
            });
            if !found.is_empty() {
                let path = self.path(dir);
                let path = path.trim_end_matches('/');
                names.extend(
                    found
                        .into_iter()
                        .map(|(n, name)| (n, format!("{path}/{name}"))),
                );
            }
            if sought.is_empty() {
                break;
            }
        }
        Ok(names)
    }
    /// A file with its number and its time, as the original shows it.
    fn introduce(&mut self, n: usize, names: &BTreeMap<usize, String>) -> Result<String> {
        let name = match (n, names.get(&n)) {
            (_, Some(name)) => name,
            (1, _) => "<The bad blocks inode>",
            (7, _) => "<The group descriptor inode>",
            (8, _) => "<The journal inode>",
            _ => "...",
        };
        let inode = self.inode(n)?;
        let more = inode.len() > 128 && word(&inode, 128) >= 12;
        let epoch = if more { long(&inode, 136) & 3 } else { 0 };
        let time = date(&zone(), long(&inode, 16) | epoch << 32)?;
        Ok(format!("{name} (inode #{n}, mod time {time})"))
    }
}

/// Whether the blocks of an inode stay where they are: those that the device has
/// damaged, and the room for more groups.
fn is_kept(n: usize) -> bool {
    matches!(n, 1 | 7)
}
/// Add runs of blocks to a line.
fn listed(mut text: String, runs: &[Range<usize>]) -> String {
    let mut whole: Vec<Range<usize>> = Vec::new();
    for run in runs {
        match whole.last_mut() {
            Some(last) if last.end == run.start => last.end = run.end,
            _ => whole.push(run.clone()),
        }
    }
    for run in whole {
        let last = run.end - 1;
        text += &match run.len() {
            1 => format!(" {last}"),
            _ => format!(" {}--{last}", run.start),
        };
    }
    text
}
/// The runs that have one of the blocks of a file, of a list in their order.
fn among<'a, 'b>(runs: &'a [&'b Part], range: Range<usize>) -> &'a [&'b Part] {
    let place = |part: &Part| part.first.unwrap_or(0);
    let from = runs.partition_point(|part| place(part) + part.count <= range.start);
    let to = from + runs[from..].partition_point(|part| place(part) < range.end);
    &runs[from..to]
}
/// The blocks that led to those of a file.
struct Pool {
    /// By how many steps they are from the data, and by the first block behind.
    known: BTreeMap<(usize, usize), usize>,
    rest: Vec<usize>,
}
/// Which blocks of pointers the runs need below one place of the inode.
fn find_lists(
    runs: &[&Part],
    per: usize,
    depth: usize,
    first: usize,
    lists: &mut Vec<(usize, usize)>,
) {
    let runs = among(runs, first..first + per.pow(depth as u32));
    if depth == 0 || runs.is_empty() {
        return;
    }
    lists.push((depth, first));
    if depth > 1 {
        let span = per.pow(depth as u32 - 1);
        (0..per).for_each(|i| find_lists(runs, per, depth - 1, first + i * span, lists));
    }
}
/// Runs in the order of the file, each as long as an extent can be.
fn joined(data: &[Part]) -> Vec<Part> {
    let mut extents: Vec<Part> = Vec::new();
    let mut data: Vec<Part> = data.to_vec();
    data.sort_unstable_by_key(|part| part.first);
    for mut part in data {
        // Both kinds of extents can have as many blocks as the shorter one.
        let most = LONGEST - usize::from(part.unwritten);
        let Some(mut first) = part.first else {
            continue;
        };
        if let Some(last) = extents.last_mut() {
            let goes_on = last.block + last.count == part.block
                && last.first == first.checked_sub(last.count)
                && last.unwritten == part.unwritten;
            if goes_on {
                let more = part.count.min(most - last.count.min(most));
                last.count += more;
                part.count -= more;
                part.block += more;
                first += more;
            }
        }
        while part.count > 0 {
            let count = part.count.min(most);
            extents.push(Part {
                first: Some(first),
                count,
                ..part
            });
            part.count -= count;
            part.block += count;
            first += count;
        }
    }
    extents
}
/// An extent as the last level of a tree has it.
fn leaf(part: &Part) -> [u8; 12] {
    let mut b = [0; 12];
    put32(&mut b, 0, part.first.unwrap_or(0));
    let long = if part.unwritten { LONGEST } else { 0 };
    put(&mut b, 4, part.count + long);
    put(&mut b, 6, part.block >> 32);
    put32(&mut b, 8, part.block & 0xffff_ffff);
    b
}
/// Write a node of a tree of extents.
fn fill(node: &mut [u8], entries: &[[u8; 12]], room: usize, depth: usize) {
    node.fill(0);
    for (at, value) in [(0, 0xf30a), (2, entries.len()), (4, room), (6, depth)] {
        put(node, at, value);
    }
    for (place, entry) in node[12..].chunks_exact_mut(12).zip(entries) {
        place.copy_from_slice(entry);
    }
}

#[test]
fn runs_become_extents() {
    let part = |first, block, count| Part {
        first: Some(first),
        block,
        count,
        unwritten: false,
        leads: None,
    };
    let found = |data: &[Part]| -> Vec<_> {
        let extents = joined(data);
        extents
            .iter()
            .map(|p| (p.first.unwrap(), p.block, p.count))
            .collect()
    };
    let parts = [
        part(9, 109, 1),
        part(0, 100, 5),
        part(5, 105, 4),
        part(20, 110, 40000),
    ];
    assert_eq!(
        found(&parts),
        [(0, 100, 10), (20, 110, 32768), (32788, 32878, 7232)]
    );
}
#[test]
fn shared_blocks_are_cut_where_their_users_change() {
    let mut own = super::maps::Blocks::new(1, 1000, 1, 1);
    own.claim(12, 1, |_| {});
    let segments = cut(&[(0, 10..14), (1, 12..20), (1, 13..14)], &own);
    let found: Vec<_> = segments
        .iter()
        .map(|s| (s.range.clone(), s.own, s.users.clone()))
        .collect();
    assert_eq!(
        found,
        [
            (10..12, false, vec![0]),
            (12..13, true, vec![0, 1]),
            (13..14, false, vec![0, 1]),
            (14..20, false, vec![1]),
        ]
    );
    assert_eq!(overlaps(&segments, &(11..13)), 0..2);
    assert_eq!(overlaps(&segments, &(20..30)), 4..4);
}
