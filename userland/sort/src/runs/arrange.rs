//! Put rows in order.
//!
//! Each row takes part as one number: 64 bits that stand for the next part of its key, a few
//! that say what those bits leave out, and the place of the row in the input. The numbers are
//! sorted without a look at the text. Only rows that are still equal then go on with the next
//! part, so a part of the text is read once and not once for each comparison.
use super::{buffer, work, Row, Sorter, Tournament, SPARE};
use crate::key::{Part, Way};
use std::{cmp::Ordering, ops::Range, sync::Mutex};

pub type Item = u128;
/// Where the rank and what goes with it begin.
const RANK: u32 = 64;
const REST: u32 = 32;
/// A row that -u leaves out.
const GONE: Item = u32::MAX as Item;

/// The place of the row in the input, unless it is left out.
pub fn place(item: Item) -> Option<usize> {
    let at = item as u32;
    (at != u32::MAX).then_some(at as usize)
}
fn pack(part: Part, at: usize) -> Item {
    Item::from(part.rank) << RANK | Item::from(part.rest) << REST | at as Item
}

/// Rows that are equal so far, and what tells them apart next.
type Tie = (Range<usize>, Way);
fn room(count: usize) -> Option<Vec<Item>> {
    let mut items = Vec::new();
    items.try_reserve_exact(count).ok()?;
    items.resize(count, 0);
    Some(items)
}

impl Way {
    /// How far above the end of an item is what has to be equal in a tie.
    fn shift(self) -> u32 {
        match self {
            Self::Text { .. } => REST,
            _ => RANK,
        }
    }
}

impl Sorter<'_> {
    /// The rows in order, or None if there is no memory for it.
    pub fn arrange(&self, rows: &[Row], threads: usize) -> Option<Vec<Item>> {
        let count = rows.len();
        // No place may look like that of a row that is left out.
        u32::try_from(count)
            .ok()
            .filter(|&count| count < u32::MAX)?;
        let mut items = room(count)?;
        let way = self.order.first();
        let load = |from: usize, items: &mut [Item]| {
            for ((at, row), item) in (from..).zip(&rows[from..]).zip(items) {
                let (key, whole) = row.key();
                *item = pack(self.order.first_part(row.rank, key.len(), whole), at);
            }
        };
        let mut ties = Vec::new();
        if threads < 2 {
            load(0, &mut items);
            items.sort_unstable();
            self.ties(&mut items, 0, way, &mut ties);
            self.refine(rows, &mut items, 0, ties);
            return Some(items);
        }
        let mut spare = room(count)?;
        // A thread that starts without the memory for its stacks ends the process.
        buffer(SPARE * threads).ok()?;
        if self.level(
            rows,
            (&mut items, &mut spare),
            0,
            (way, load),
            threads,
            &mut ties,
        ) {
            std::mem::swap(&mut items, &mut spare);
        }
        while let Some((span, way)) = ties.pop() {
            let (from, count) = (span.start, span.len());
            let spare = &mut spare[span.clone()];
            let items = &mut items[span];
            let moved = if let Way::Compare = way {
                let moved = in_turns(items, spare, threads, |a, b| self.compare(rows, a, b));
                self.leave_out(rows, if moved { spare } else { items }, threads);
                moved
            } else {
                let rank = |_: usize, items: &mut [Item]| self.rank(rows, items, way);
                self.level(rows, (items, spare), from, (way, rank), threads, &mut ties)
            };
            if moved {
                let part = count.div_ceil(threads);
                let copies = items.chunks_mut(part).zip(spare.chunks(part));
                work(threads, copies, |(to, from): (&mut [Item], &[Item])| {
                    to.copy_from_slice(from)
                });
            }
        }
        Some(items)
    }

    /// Put rows that are equal so far in order in several threads, all but the ones that are
    /// still equal after the part WAY and are too many for one thread. Those are ties for the
    /// next time. RANK gives items their numbers, from a place on. Return whether the result
    /// is in the spare room.
    fn level(
        &self,
        rows: &[Row],
        (items, spare): (&mut [Item], &mut [Item]),
        from: usize,
        (way, rank): (Way, impl Fn(usize, &mut [Item]) + Sync),
        threads: usize,
        ties: &mut Vec<Tie>,
    ) -> bool {
        let part = items.len().div_ceil(threads);
        let starts = (0..).step_by(part);
        work(
            threads,
            starts.zip(items.chunks_mut(part)),
            |(at, items)| {
                rank(at, items);
                items.sort_unstable();
            },
        );
        let shift = way.shift();
        // Items that are equal so far stay together, in one thread.
        let spans = divide(items, part, threads, |a, b| (a >> shift).cmp(&(b >> shift)));
        let is_ordered = is_ordered(items, part, |a, b| a < b);
        let large = Mutex::new(ties);
        let finish = |at: usize, items: &mut [Item]| {
            let mut ties = Vec::new();
            self.ties(items, from + at, way, &mut ties);
            if let Ok(mut large) = large.lock() {
                large.extend(ties.extract_if(.., |(span, _)| span.len() > part));
            }
            self.refine(rows, items, from + at, ties);
        };
        if is_ordered {
            let jobs = parts_of(items, &spans);
            work(threads, jobs.into_iter(), |(at, _, items)| {
                finish(at, items)
            });
            return false;
        }
        let items = &*items;
        let jobs = parts_of(spare, &spans);
        work(threads, jobs.into_iter(), |(at, spans, out)| {
            let lists = spans.iter().map(|span| &items[span.clone()]);
            merge(lists.collect(), out, |a, b| a < b);
            finish(at, out)
        });
        true
    }

    /// Give rows the numbers for the next part of their keys.
    fn rank(&self, rows: &[Row], items: &mut [Item], way: Way) {
        for item in items {
            let at = *item as u32 as usize;
            let row = &rows[at];
            let part = self.order.part(way, self.line(row));
            *item = pack(part, at);
        }
    }

    /// Settle all ties. FROM is where the items begin in what the spans count.
    fn refine(&self, rows: &[Row], items: &mut [Item], from: usize, mut ties: Vec<Tie>) {
        while let Some((span, way)) = ties.pop() {
            let items = &mut items[span.start - from..span.end - from];
            if items.len() == 2 || matches!(way, Way::Compare) {
                items.sort_unstable_by(|a, b| self.compare(rows, a, b));
                self.leave_out(rows, items, 1);
                continue;
            }
            self.rank(rows, items, way);
            items.sort_unstable();
            self.ties(items, span.start, way, &mut ties);
        }
    }

    /// Find the rows whose numbers do not tell them apart, in the order of their numbers for
    /// the part WAY.
    fn ties(&self, items: &mut [Item], from: usize, way: Way, ties: &mut Vec<Tie>) {
        let shift = way.shift();
        let mut start = 0;
        while start < items.len() {
            let same = items[start] >> shift;
            let more = items[start + 1..].iter();
            let end = start + 1 + more.take_while(|&&item| item >> shift == same).count();
            if end - start > 1 {
                let tie = &mut items[start..end];
                let rests = tie.iter().map(|&item| (item >> REST) as u32);
                match self.order.after(way, rests.max().unwrap_or(0)) {
                    Some(way) => ties.push((from + start..from + end, way)),
                    // They are in the order of the input.
                    None if self.order.unique => tie[1..].fill(GONE),
                    None => (),
                }
            }
            start = end;
        }
    }

    fn compare(&self, rows: &[Row], a: &Item, b: &Item) -> Ordering {
        self.cmp(&rows[*a as u32 as usize], &rows[*b as u32 as usize])
    }

    /// With -u, keep the first of rows in order that have equal keys.
    fn leave_out(&self, rows: &[Row], items: &mut [Item], threads: usize) {
        if !self.order.unique {
            return;
        }
        let alone = |items: &mut [Item]| {
            let mut last = None;
            for item in items {
                let Some(at) = place(*item) else { continue };
                let row = &rows[at];
                match last {
                    Some(last) if self.keys(last, row).is_eq() => *item = GONE,
                    _ => last = Some(row),
                }
            }
        };
        let part = items.len().div_ceil(threads);
        work(threads, items.chunks_mut(part), alone);
        // The first of each part can be like the last one before it.
        let mut last: Option<&Row> = None;
        for items in items.chunks_mut(part) {
            let Some(at) = place(items[0]) else { continue };
            let row = &rows[at];
            if last.is_some_and(|last| self.keys(last, row).is_eq()) {
                items[0] = GONE;
            }
            let kept = items.iter().rev().find_map(|&item| place(item));
            last = kept.map(|at| &rows[at]).or(last);
        }
    }
}

/// Sort in several threads: a part of the items in each, and then a part of the result in
/// each. No two items are equal, so neither the parts nor the turns of the threads can change
/// the result. Return whether it is in the spare room.
fn in_turns(
    items: &mut [Item],
    spare: &mut [Item],
    threads: usize,
    cmp: impl Fn(&Item, &Item) -> Ordering + Sync,
) -> bool {
    let part = items.len().div_ceil(threads);
    work(threads, items.chunks_mut(part), |items: &mut [Item]| {
        items.sort_unstable_by(&cmp)
    });
    let is_before = |a: &Item, b: &Item| cmp(a, b).is_lt();
    if is_ordered(items, part, is_before) {
        return false;
    }
    let spans = divide(items, part, threads, &cmp);
    let items = &*items;
    let jobs = parts_of(spare, &spans);
    work(threads, jobs.into_iter(), |(_, spans, out)| {
        let lists = spans.iter().map(|span| &items[span.clone()]);
        merge(lists.collect(), out, is_before)
    });
    true
}

/// Whether lists of this length that are in order are so together.
fn is_ordered(items: &[Item], part: usize, is_before: impl Fn(&Item, &Item) -> bool) -> bool {
    (part..items.len())
        .step_by(part)
        .all(|at| is_before(&items[at - 1], &items[at]))
}

/// Divide lists of this length, each in order, into so many parts of the result. Each part has
/// a span of each list.
fn divide(
    items: &[Item],
    part: usize,
    count: usize,
    cmp: impl Fn(&Item, &Item) -> Ordering,
) -> Vec<Vec<Range<usize>>> {
    // Items at even steps through each list tell where to divide all of them.
    let step = part.div_ceil(count * 8);
    let samples = items
        .chunks(part)
        .flat_map(|list| list.iter().step_by(step));
    let mut samples: Vec<Item> = samples.copied().collect();
    samples.sort_unstable_by(&cmp);
    let mut starts: Vec<usize> = (0..items.len()).step_by(part).collect();
    let mut parts = Vec::with_capacity(count);
    for i in 1..=count {
        let to = samples.get(i * samples.len() / count);
        let spans = starts.iter_mut().zip(items.chunks(part)).enumerate();
        let spans = spans.map(|(i, (start, list))| {
            let below = to.map(|to| list.partition_point(|item| cmp(item, to).is_lt()));
            let end = i * part + below.unwrap_or(list.len());
            std::mem::replace(start, end)..end
        });
        parts.push(spans.collect());
    }
    parts
}

/// The room for each part of the result, and where it begins.
fn parts_of<'a>(
    mut out: &'a mut [Item],
    parts: &'a [Vec<Range<usize>>],
) -> Vec<(usize, &'a [Range<usize>], &'a mut [Item])> {
    let mut at = 0;
    let mut rooms = Vec::with_capacity(parts.len());
    for spans in parts {
        let count = spans.iter().map(Range::len).sum();
        let (room, rest) = out.split_at_mut(count);
        rooms.push((at, &spans[..], room));
        (out, at) = (rest, at + count);
    }
    rooms
}

/// Merge lists that together are as long as OUT.
fn merge(mut lists: Vec<&[Item]>, out: &mut [Item], is_before: impl Fn(&Item, &Item) -> bool) {
    let before = |lists: &[&[Item]], a: usize, b: usize| match (lists[a].first(), lists[b].first())
    {
        (Some(a), Some(b)) => is_before(a, b),
        (a, _) => a.is_some(),
    };
    let mut next = Tournament::new(lists.len(), |a, b| before(&lists, a, b));
    for out in out {
        let list = &mut lists[next.winner()];
        let Some((first, rest)) = list.split_first() else {
            return;
        };
        (*out, *list) = (*first, rest);
        next.replay(|a, b| before(&lists, a, b));
    }
}
