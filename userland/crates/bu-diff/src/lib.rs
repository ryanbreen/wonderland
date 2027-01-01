//! Byte-preserving line comparisons. Pass complete header labels (including
//! any timestamps) and the resolved color policy to Diff::render.
#![forbid(unsafe_code)]
mod anchors;
mod indents;
mod lines;
mod pairs;
mod patch;
pub mod program;
mod render;
mod rows;
pub use anchors::Anchors;
pub use lines::Lines;
use lines::Rows;
use pairs::{Edits, Found, Memory, Split};
pub use patch::{
    apply, apply_defined, apply_ed, apply_partial, extent, merge, rewrite, Applied, Merged,
    Outcome, Partial, PatchError, PatchOptions, Placement, Style,
};
pub use render::{Format, IncompleteEd};
use rows::Id;
use std::{borrow::Cow, ops::Range};

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub enum Space {
    #[default]
    Exact,
    Changes,
    All,
}

pub type LinePredicate<'a> = dyn Fn(&[u8]) -> bool + 'a;

#[derive(Default)]
pub struct Options<'a> {
    pub ignore_case: bool,
    pub tab_width: Option<usize>,
    pub trim_end: bool,
    /// How many of the lines that the files share at their start and at their end
    /// an edit can move over. Give at least the lines of context of the output.
    pub horizon: usize,
    pub space: Space,
    pub ignore_blank: bool,
    /// Match any compiled -I expression on the original line without LF.
    /// Suppression requires every changed line on both sides to qualify.
    pub ignore: Option<&'a LinePredicate<'a>>,
    pub strip_trailing_cr: bool,
    /// Require a shortest script, even in large-file mode.
    pub minimal: bool,
    /// Assume large files with many small changes. This chooses the same lines as the
    /// default: see the README.
    pub speed_large_files: bool,
    /// What holds the comparison together besides a short script.
    pub anchors: Anchors,
    /// Of the places that a change can have, choose one by how the lines are indented.
    pub by_indent: bool,
}

struct Change {
    old: Range<usize>,
    new: Range<usize>,
    ignored: bool,
}
pub struct Diff<'a> {
    a: Lines<'a>,
    b: Lines<'a>,
    changes: Vec<Change>,
}

impl<'a> Diff<'a> {
    pub fn edits(&self) -> impl Iterator<Item = (Range<usize>, Range<usize>)> + '_ {
        self.changes
            .iter()
            .filter(|c| !c.ignored)
            .map(|c| (c.old.clone(), c.new.clone()))
    }
    pub fn lines(&self, old: bool) -> &Lines<'a> {
        if old {
            &self.a
        } else {
            &self.b
        }
    }
    pub fn different(&self) -> bool {
        self.changes.iter().any(|c| !c.ignored)
    }
    /// Number of insertions plus deletions before hunk suppression.
    pub fn distance(&self) -> usize {
        self.changes.iter().map(|c| c.old.len() + c.new.len()).sum()
    }
}

fn content(s: &[u8]) -> &[u8] {
    s.strip_suffix(b"\n").unwrap_or(s)
}
fn is_exact(o: &Options) -> bool {
    o.space == Space::Exact && !o.ignore_case && !o.trim_end && o.tab_width.is_none()
}
/// Write what the options leave of a line.
fn key(line: &[u8], o: &Options, out: &mut Vec<u8>) {
    let start = out.len();
    let mut data = content(line);
    if o.trim_end {
        while data.last().is_some_and(u8::is_ascii_whitespace) {
            data = &data[..data.len() - 1];
        }
    }
    if o.space != Space::Exact {
        // Each byte is written, and counts if it stays. So no step waits for a guess of which
        // bytes are space. What is left is never longer than what was read.
        out.resize(start + data.len() + 1, 0);
        let room = &mut out[start..];
        let (mut len, mut gap) = (0, false);
        for &c in data {
            let space = matches!(c, b' ' | 9..=13);
            room[len] = b' ';
            len += usize::from(gap & !space);
            room[len] = c;
            len += usize::from(!space);
            gap = space & (o.space == Space::Changes);
        }
        out.truncate(start + len);
    } else {
        let mut cells = data.split(|&c| c == b'\t' && o.tab_width.is_some_and(|w| w > 0));
        out.extend_from_slice(cells.next().unwrap_or_default());
        for cell in cells {
            let (w, col) = (o.tab_width.unwrap_or(1), out.len() - start);
            out.resize(out.len() + w - col % w, b' ');
            out.extend_from_slice(cell);
        }
        // A missing newline is less space at the end of the line.
        if !o.trim_end && line.ends_with(b"\n") {
            out.push(b'\n');
        }
    }
    if o.ignore_case {
        out[start..].make_ascii_lowercase();
    }
}

pub fn compare<'a>(left: &'a [u8], right: &'a [u8], options: &Options) -> Diff<'a> {
    let texts = [left, right].map(|text| {
        if options.strip_trailing_cr {
            without_cr(text)
        } else {
            text.into()
        }
    });
    let [a, b] = lines::split(texts, options.horizon);
    let mut changes = edits(&a.middle(), &b.middle(), a.before(), options);
    if options.ignore_blank || options.ignore.is_some() {
        for c in &mut changes {
            let lines = a.iter(c.old.clone()).chain(b.iter(c.new.clone()));
            c.ignored = lines.map(content).all(|s| {
                (options.ignore_blank
                    && (s.is_empty()
                        || (options.space != Space::Exact || options.trim_end)
                            && s.iter().all(|&x| x.is_ascii_whitespace() || x == 11)))
                    || options.ignore.is_some_and(|matches| matches(s))
            });
        }
    }
    Diff { a, b, changes }
}

/// The text with each CR before a newline left out.
fn without_cr(text: &[u8]) -> Cow<'_, [u8]> {
    let mut out = Vec::new();
    let mut done = 0;
    bu_sys::places::each(text, b'\n', |at| {
        if at > 0 && text[at - 1] == b'\r' {
            out.extend_from_slice(&text[done..at - 1]);
            done = at;
        }
    });
    if done == 0 {
        return text.into();
    }
    out.extend_from_slice(&text[done..]);
    out.into()
}

/// The changes from the lines `a` to the lines `b`, as [`compare`] finds them, for a caller
/// that has split its files. The options that strip or ignore whole lines have no effect.
pub fn compare_lines(
    a: &[&[u8]],
    b: &[&[u8]],
    options: &Options,
) -> Vec<(Range<usize>, Range<usize>)> {
    // Lines that only count as the same do not end the comparison early.
    let same = |(x, y): &(&&[u8], &&[u8])| bu_bytes::same(x, y);
    let start = a.iter().zip(b).take_while(same).count();
    let rest = a[start..].iter().rev().zip(b[start..].iter().rev());
    let tail = rest.take_while(same).count();
    let [start, tail] = [start, tail].map(|n| n.saturating_sub(options.horizon));
    let (a, b) = (&a[start..a.len() - tail], &b[start..b.len() - tail]);
    let changes = edits(&a, &b, start, options);
    changes.into_iter().map(|c| (c.old, c.new)).collect()
}

/// The changes between two parts of files, each of which begins after `start` lines.
fn edits<R: Rows>(a: &R, b: &R, start: usize, options: &Options) -> Vec<Change> {
    let (ids, kinds) = if is_exact(options) {
        rows::number(a, b, rows::Same(a, b))
    } else {
        rows::number(a, b, Folded::new(a, b, options))
    };
    let looks = options
        .by_indent
        .then(|| (indents::indents(a), indents::indents(b)));
    let looks = looks.as_ref().map(|(a, b)| (&a[..], &b[..])).unzip();
    let [a, b] = [&ids[0][..], &ids[1][..]];

    let mut deleted = vec![true; a.len()];
    let mut inserted = vec![true; b.len()];
    // Start with every original row changed. Only matched pairs survive.
    let mut retain = |i: usize, j: usize| {
        deleted[i] = false;
        inserted[j] = false;
    };
    if options.anchors == Anchors::None {
        shortest(a, b, kinds, options, &mut retain);
    } else {
        let mut rest = Vec::new();
        let anchors = options.anchors;
        anchors::Search {
            a,
            b,
            kinds,
            anchors,
        }
        .run(&mut retain, &mut rest);
        // Each of those parts is a comparison of its own, and has few of the kinds of rows.
        let mut names = vec![Id::MAX; kinds];
        for (l, r) in rest {
            let mut used = Vec::new();
            let mut name = |&row: &Id| {
                if names[row as usize] == Id::MAX {
                    names[row as usize] = used.len() as Id;
                    used.push(row);
                }
                names[row as usize]
            };
            let x: Vec<Id> = a[l.clone()].iter().map(&mut name).collect();
            let y: Vec<Id> = b[r.clone()].iter().map(&mut name).collect();
            let mut keep = |i: usize, j: usize| retain(l.start + i, r.start + j);
            shortest(&x, &y, used.len(), options, &mut keep);
            used.iter().for_each(|&row| names[row as usize] = Id::MAX);
        }
    }
    slide(a, &mut deleted, &inserted, looks.0);
    slide(b, &mut inserted, &deleted, looks.1);
    let mut changes = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < a.len() || j < b.len() {
        let (u, v) = (i, j);
        while i < a.len() && deleted[i] {
            i += 1;
        }
        while j < b.len() && inserted[j] {
            j += 1;
        }
        if i != u || j != v {
            changes.push(Change {
                old: start + u..start + i,
                new: start + v..start + j,
                ignored: false,
            });
        }
        i += 1;
        j += 1;
    }
    changes
}

/// Tell which pairs of rows stay for a short script.
fn shortest(
    a: &[Id],
    b: &[Id],
    kinds: usize,
    options: &Options,
    retain: &mut impl FnMut(usize, usize),
) {
    let (rows_a, rows_b) = candidates(a, b, kinds, options);
    let x: Vec<_> = rows_a.iter().map(|&i| a[i as usize]).collect();
    let y: Vec<_> = rows_b.iter().map(|&j| b[j as usize]).collect();
    search(&x, &y, kinds, options, &mut |i, j| {
        retain(rows_a[i] as usize, rows_b[j] as usize)
    });
}

/// What the options leave of the lines of two files.
struct Folded<'a, R> {
    second: &'a R,
    options: &'a Options<'a>,
    text: Vec<u8>,
    starts: Vec<usize>,
}
impl<'a, R: Rows> Folded<'a, R> {
    fn new(first: &R, second: &'a R, options: &'a Options) -> Self {
        let count = first.count();
        let size = (0..count).map(|at| first.row(at).len()).sum();
        let mut all = Self {
            second,
            options,
            text: Vec::with_capacity(size),
            starts: Vec::with_capacity(count + 1),
        };
        all.starts.push(0);
        for at in 0..count {
            all.push(first.row(at));
        }
        all
    }
    fn push(&mut self, line: &[u8]) {
        key(line, self.options, &mut self.text);
        self.starts.push(self.text.len());
    }
}
impl<R: Rows> rows::Keys for Folded<'_, R> {
    #[inline(always)]
    fn key(&self, number: u32) -> &[u8] {
        let at = number as usize;
        &self.text[self.starts[at]..self.starts[at + 1]]
    }
    fn of_second(&mut self, at: usize) -> u32 {
        self.push(self.second.row(at));
        self.starts.len() as u32 - 2
    }
    fn take_back(&mut self) {
        self.starts.pop();
        self.text.truncate(self.starts.last().copied().unwrap_or(0));
    }
}

/// The lines of a file, each with its newline.
pub fn split_lines(text: &[u8]) -> Vec<&[u8]> {
    lines::rows(text)
}

/// The indices of the rows of `a` and of `b` that take part in the search. A row that the
/// other side lacks cannot match. A row that occurs too often on the other side can match
/// in too many places to say much, so it is set aside too, when enough of the rows around
/// it are ones that the other side lacks.
///
/// Every number here and in `set_aside` was measured on Debian 13's diff 3.10 as a black
/// box, by asking which lines it reports as unchanged, unless its note says otherwise. In
/// the notes, `A` is a line that the other file lacks and `F` is one that it holds once
/// more than the limit. The other file offers each `F` in its place, so an `F` that is
/// reported as changed was set aside.
fn candidates(a: &[Id], b: &[Id], kinds: usize, options: &Options) -> (Vec<u32>, Vec<u32>) {
    let count = |rows: &[Id]| {
        let mut counts = vec![0u32; kinds];
        for &id in rows {
            counts[id as usize] += 1;
        }
        counts
    };
    let (in_a, in_b) = (count(a), count(b));
    if options.minimal {
        // With --minimal no F was set aside with up to 3,000 copies in the other file.
        // Leaving out only the A changed the choice among equally short scripts in 534 of
        // 3,000 random pairs, and leaving out nothing changed it in none. But the search
        // passes each A in each path. This limit is for our own time: a pair of 40,000 lines
        // with few in common takes 0.2 seconds with it and 1.7 without. The most in 750 pairs
        // of real files was 7,176. Past it the A are left out, and the script is as short but
        // can be another one.
        const ABSENT_ROWS: usize = 10_000;
        let absent = |rows: &[Id], counts: &[u32]| {
            rows.iter().filter(|&&id| counts[id as usize] == 0).count()
        };
        if absent(a, &in_b) + absent(b, &in_a) <= ABSENT_ROWS {
            return ((0..a.len() as u32).collect(), (0..b.len() as u32).collect());
        }
    }
    (
        informative(a, &in_b, options),
        informative(b, &in_a, options),
    )
}

/// The indices of the rows of one side that take part, by how often each row occurs on the
/// other side.
fn informative(rows: &[Id], counts: &[u32], options: &Options) -> Vec<u32> {
    // One line among 50 to 5,000 lines, K times in the other file, bisected over K: it is
    // set aside from K = 6 in a file of 50 or 200 lines, 11 at 400, 21 at 2,000, and 41 at
    // 5,000, whatever the size of the other file. Bisected over the size of its own file,
    // the limit doubles at 256, 1,024, 4,096, 16,384, and 65,536 lines, and it has doubled
    // again at 262,144. Only the part between the common ends counts, for the size and for
    // K, with the lines of the ends that --horizon-lines keeps.
    const FREQUENT: u32 = 5;
    const FIRST_DOUBLING: usize = 256;
    const GROWTH: usize = 4;
    let mut limit = FREQUENT;
    let mut size = FIRST_DOUBLING;
    while size <= rows.len() {
        limit *= 2;
        size *= GROWTH;
    }
    let count = |id: Id| counts[id as usize];
    let mut kept: Vec<_> = rows.iter().map(|&id| count(id) != 0).collect();
    if !options.minimal && counts.iter().any(|&n| n > limit) {
        // A run is a stretch of A and F, up to a line that the other file holds 1 to LIMIT
        // times or an end of the part. An F at either end of a run stays, and does not
        // count in it: with 0, 2, or 5 F before the first A, a block of 4 F needs 64 lines
        // from that A on, and 5 single F need 20 with 0, 4, or 16 F before it.
        let mut start = 0;
        while start < rows.len() {
            let len = rows[start..]
                .iter()
                .take_while(|&&id| count(id) == 0 || count(id) > limit)
                .count();
            let run = &mut kept[start..start + len];
            if let Some(first) = run.iter().position(|&frequent| !frequent) {
                let last = run.iter().rposition(|&frequent| !frequent).unwrap_or(first);
                set_aside(&mut run[first..=last]);
            }
            start += len + 1;
        }
    }
    let mut places = Vec::with_capacity(rows.len());
    places.extend(
        (0u32..)
            .zip(&kept)
            .filter(|(_, &kept)| kept)
            .map(|(i, _)| i),
    );
    places
}

/// Set aside the frequent rows of one run, which starts and ends with an absent one. On
/// entry, `kept` is true for the frequent rows and false for the absent ones.
fn set_aside(kept: &mut [bool]) {
    let len = kept.len();
    // J single F spread over the run, bisected over its length: all are set aside from
    // 16 lines for J = 4, 20 for 5, 32 for 8, 100 for 25, 256 for 64, and 800 for 200,
    // and all stay in a shorter run.
    const SHARE: usize = 4;
    if kept.iter().filter(|&&frequent| frequent).count() * SHARE > len {
        return;
    }
    // One block of M neighboring F in the middle, bisected over the length of the run: it
    // is set aside from 16 lines for M = 2, 64 for 3 and 4, 256 for 5 and 8, 1,024 for 9
    // and 16, 4,096 for 17 and 32, and 16,384 for 33.
    const FIRST_LONGER_BLOCK: usize = 16;
    const BLOCK_GROWTH: usize = 4;
    let mut block = 1;
    let mut size = FIRST_LONGER_BLOCK;
    while size <= len {
        block *= 2;
        size *= BLOCK_GROWTH;
    }
    // One F at each place of a run of 20 to 40,000 lines stays at the first 3 places and at
    // the last 3. An F after others stays while no 3 A in a row came before it: the last F
    // of FAAF and of AFAAF stays, and the last F of FAAAF does not.
    const GAP: usize = 3;
    // The same with F AF AF .. from the edge: an F stays at place 8 (from 0) after an A at
    // place 7, and at 9 to 13 when F fill the places from 8, but not at 9 after an A at 8.
    // It is so in runs of 40 to 20,000 lines.
    const EDGE: usize = 8;
    let edge = |place: &mut dyn Iterator<Item = bool>| {
        let mut gap = 0;
        place
            .enumerate()
            .take_while(|&(at, frequent)| {
                gap = if frequent { 0 } else { gap + 1 };
                frequent || at < EDGE && gap < GAP
            })
            .count()
    };
    let first = edge(&mut kept.iter().copied());
    let last = len - edge(&mut kept.iter().rev().copied());
    let mut i = 0;
    while i < len {
        let start = i;
        while kept[i] {
            i += 1;
        }
        if i - start <= block {
            for at in start.max(first)..i.min(last) {
                kept[at] = false;
            }
        }
        i += 1;
    }
}

/// Find the pairs of rows that stay.
fn search(
    x: &[Id],
    y: &[Id],
    kinds: usize,
    options: &Options,
    retain: &mut impl FnMut(usize, usize),
) {
    let mut memory = Memory::default();
    // The steps that `pairs` may take in all, for each row and besides. `Memory::split` says
    // what a step is. In 239 pairs of files with moved, reordered, or unrelated blocks, of
    // 600 to 45,000 lines, the script is longer than that of Debian 13's diff 3.10 in 5.
    // It is so in 14 with 2^18 besides, in 13 with 2^20, and in 7 with 48 for each row. Half
    // of the time of frontiers of depth 155 alone is enough for all of them, and the
    // slowest takes about twice as long. With 192 for each row, it takes 2.3 times as long.
    const STEPS: usize = 96;
    const MORE_STEPS: usize = 1 << 21;
    let mut steps = STEPS * (x.len() + y.len()) + MORE_STEPS;
    // How many times `pairs` may go over all rows, when it takes a few steps for each. The
    // most in 22 hard pairs of 900,000 lines a side was 17.
    const TIMES: usize = 32;
    let mut rows = TIMES * (x.len() + y.len());
    let mut pending = vec![(0..x.len(), 0..y.len(), None, usize::MAX)];
    while let Some((mut l, mut r, known, mut fit)) = pending.pop() {
        while !l.is_empty() && !r.is_empty() && x[l.start] == y[r.start] {
            retain(l.start, r.start);
            l.start += 1;
            r.start += 1;
        }
        while !l.is_empty() && !r.is_empty() && x[l.end - 1] == y[r.end - 1] {
            l.end -= 1;
            r.end -= 1;
            retain(l.end, r.end);
        }
        if l.is_empty() || r.is_empty() {
            continue;
        }
        let (a, b) = (&x[l.clone()], &y[r.clone()]);
        let work = (&mut memory, &mut steps, &mut rows, &mut fit);
        if let Some(split) = bisect(a, b, kinds, known, options.minimal, work) {
            let (i, j) = (l.start + split.at.0, r.start + split.at.1);
            let [first, second] = split.parts;
            pending.push((l.start..i, r.start..j, first, fit));
            pending.push((i..l.end, j..r.end, second, fit));
        }
    }
}

/// Where to split two sides that differ at both ends, or nothing if they share no row.
/// The numbers are the steps that are left, the rows that `pairs` may still go over, and how
/// many rows two sides can have for it to try them.
fn bisect(
    a: &[Id],
    b: &[Id],
    kinds: usize,
    known: Option<Edits>,
    minimal: bool,
    (memory, steps, rows, fit): (&mut Memory, &mut usize, &mut usize, &mut usize),
) -> Option<Split> {
    let (n, m) = (a.len(), b.len());
    // The frontiers take time that grows with the square of their depth, and `pairs` finds
    // the same split in time that hardly grows with it. So the frontiers only do the small
    // searches, for which they are faster. About 99 of 100 changes of source files
    // need no more: the 99th percentile was 155 for the 600 that this was first measured on,
    // and is 158 for those of tests/data. Between 60 and 250 the depth changes no choice of
    // lines in these 600, and changed none in 192 pairs with moved blocks. Up to the square root of the
    // rows, the time is linear too.
    const DEPTH: usize = 155;
    let limit = (n + m).div_ceil(2);
    // Without `pairs`, the time is linear. Three frontiers in a row pass at least as many
    // rows as they are deep: where the path of one ends early, no pair is near for the next
    // one from the same side.
    let tried = !minimal && n + m > (*rows).min(*fit);
    if !minimal && !tried {
        *rows -= n + m;
    }
    let mut depth = if tried {
        DEPTH
    } else {
        DEPTH.max((n + m).isqrt())
    };
    // For the shortest script, both ways take as long as they need. Begin with what is done
    // in linear time, and go on with the way that ends first.
    let tries: &mut [_] = if minimal {
        &mut [(depth, 0), ((n * (m / 64 + 1)).isqrt(), usize::MAX)]
    } else {
        &mut [(depth, *steps)]
    };
    let mut best = None;
    for (deeper, left) in tries {
        depth = depth.max(*deeper);
        let deep = known.is_some_and(|known| known.exact && known.most > 2 * depth);
        if !deep {
            match frontiers(a, b, depth.min(limit), &mut memory.fronts) {
                Ok(split) => return Some(split),
                Err(split) => best = Some(split),
            }
        }
        if tried {
            break;
        }
        let found = memory.split(a, b, kinds, known, left);
        if !minimal {
            *steps = *left;
        }
        match found {
            Found::Split(split) if split.exact() => return Some(split),
            Found::Nothing => return None,
            // Another try goes over all rows. A part that is hardly smaller would end so too.
            Found::Crowd if !minimal => *fit = (n + m) / 2,
            Found::Split(split) if !minimal => {
                *fit = (n + m) / 4 * 3;
                return Some(split);
            }
            _ => {}
        }
    }
    // Every row that both sides have is in too many pairs.
    match best {
        Some(split) if !minimal => Some(split),
        _ => {
            let depth = if minimal { limit } else { depth };
            frontiers(a, b, depth, &mut memory.fronts).map_or_else(Some, Some)
        }
    }
}

/// Myers, Algorithmica 1 (1986), section 4. Each frontier stores the
/// furthest x reached on diagonal k=x-y. Reverse coordinates count from
/// the opposite corner. The first overlap bisects a shortest edit path.
/// Without one up to `depth`, the error is the end of the path with the most matches.
fn frontiers(a: &[Id], b: &[Id], depth: usize, fronts: &mut [Vec<i32>; 2]) -> Result<Split, Split> {
    let (n, m) = (a.len() as isize, b.len() as isize);
    let depth = depth as isize;
    let delta = n - m;
    let idx = |k: isize| (depth + 1 + k) as usize;
    for front in fronts.iter_mut() {
        front.clear();
        front.resize(2 * depth as usize + 3, -1);
        front[idx(1)] = 0;
    }
    let [front, back] = fronts;
    let mut best = (0, (n / 2, m / 2));
    for d in 0..=depth {
        for reverse in [false, true] {
            let (v, other) = if reverse {
                (&mut *back, &*front)
            } else {
                (&mut *front, &*back)
            };
            let previous = if reverse { d } else { d - 1 };
            for offset in (-d..=d).step_by(2) {
                let k = if reverse { offset } else { -offset };
                let (left, right) = (v[idx(k - 1)] as isize, v[idx(k + 1)] as isize);
                let mut x = if k == -d || (k != d && left < right) {
                    right
                } else {
                    left + 1
                };
                let mut y = x - k;
                if x < n && y < m {
                    let (i, j) = (x as usize, y as usize);
                    let same = |(one, other): &(&Id, &Id)| one == other;
                    let run = if reverse {
                        let (a, b) = (&a[..a.len() - i], &b[..b.len() - j]);
                        a.iter().rev().zip(b.iter().rev()).take_while(same).count()
                    } else {
                        a[i..].iter().zip(&b[j..]).take_while(same).count()
                    };
                    x += run as isize;
                    y += run as isize;
                }
                // Each edit consumes one row and each match consumes two.
                // Keep the earliest path on ties so extra edits cannot
                // move the split past the last match or outside the grid.
                let matches = (x + y - d) / 2;
                if matches > best.0 {
                    best = (matches, if reverse { (n - x, m - y) } else { (x, y) });
                }
                // `number` takes no more lines than fit.
                v[idx(k)] = x as i32;
                let opposite = delta - k;
                if (delta & 1) == isize::from(!reverse)
                    && opposite.abs() <= previous
                    && x + other[idx(opposite)] as isize >= n
                {
                    if reverse {
                        let at = ((n - x) as usize, (m - y) as usize);
                        return Ok(Split::new(at, [previous, d], true));
                    }
                    return Ok(Split::new((x as usize, y as usize), [d, previous], true));
                }
            }
        }
    }
    let (_, (i, j)) = best;
    Err(Split {
        at: (i as usize, j as usize),
        parts: [None; 2],
    })
}

// Index each gap by the number of unchanged rows before it. Prefer to
// join neighboring runs, then align deletions with insertions in that gap.
fn slide(rows: &[Id], changed: &mut [bool], other: &[bool], looks: Option<&[Option<u32>]>) {
    let mut gaps = vec![false; other.len() + 1];
    let mut rank = 0;
    for &edit in other {
        if edit {
            gaps[rank] = true;
        } else {
            rank += 1;
        }
    }
    let mut i = 0;
    rank = 0;
    while i < rows.len() {
        if !changed[i] {
            i += 1;
            rank += 1;
            continue;
        }
        let mut first = i;
        while i < rows.len() && changed[i] {
            i += 1;
        }
        loop {
            let len = i - first;
            while first > 0 && rows[first - 1] == rows[i - 1] {
                first -= 1;
                i -= 1;
                rank -= 1;
                changed[first] = true;
                changed[i] = false;
                while first > 0 && changed[first - 1] {
                    first -= 1;
                }
            }
            let mut aligned = None;
            loop {
                if gaps[rank] {
                    aligned = Some(i);
                }
                if i == rows.len() || rows[first] != rows[i] {
                    break;
                }
                changed[first] = false;
                changed[i] = true;
                first += 1;
                i += 1;
                rank += 1;
                if i < rows.len() && changed[i] {
                    aligned = None;
                }
                while i < rows.len() && changed[i] {
                    i += 1;
                }
            }
            if len == i - first {
                // A run of the same lines says little, however long it is.
                const PLACES: usize = 100;
                let best = looks.filter(|_| aligned.is_none()).map(|looks| {
                    let same = |up: &usize| first > *up && rows[first - up - 1] == rows[i - up - 1];
                    let most = (0..PLACES).take_while(same).count();
                    i - indents::higher(looks, i, len, most)
                });
                if let Some(end) = aligned.or(best) {
                    while i > end {
                        first -= 1;
                        i -= 1;
                        rank -= 1;
                        changed[first] = true;
                        changed[i] = false;
                    }
                }
                break;
            }
        }
    }
}
