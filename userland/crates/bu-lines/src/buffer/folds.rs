//! The folds of a text in one window: Vim's reference manual, fold.txt. This knows where they
//! are and which are closed, and moves them with the lines. What they come from is in folds.rs.
use super::super::syntax::blocks;
use std::ops::Range;

/// So many folds can be in each other.
pub(crate) const DEEPEST: usize = 20;
/// And so many that are made one by one.
const DEEPEST_MADE: usize = 1000;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) enum State {
    Open,
    Closed,
    /// As the option foldlevel says.
    #[default]
    ByLevel,
}

/// A fold, whose first row counts from the first one of the fold around it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Fold {
    pub top: usize,
    pub len: usize,
    pub state: State,
    pub inner: Vec<Fold>,
}

impl Fold {
    pub fn end(&self) -> usize {
        self.top + self.len
    }
}

/// What a line says about the folds.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) enum Said {
    /// It is in this many folds.
    #[default]
    Unknown,
    Level(u8),
    /// The first of so many starts there, also if the line above is in as many.
    Start(u8),
    /// The fold of this level ends after the line.
    End(u8),
    More(u8),
    /// This many folds end after it.
    Less(u8),
    /// As the line above or the one below, whichever is lower.
    Either,
    /// The markers in it: read again for each level that comes before.
    Marked,
    /// The blocks in it, the same, where something of the language is open.
    Blocks(u64),
}

/// How many folds a line is in, how many of those the line above is in too, and how many go on
/// after it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Level {
    pub said: Said,
    pub level: u8,
    pub joined: u8,
    pub next: u8,
}

/// A closed fold, with its first and its last row, from 0.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Closed {
    pub rows: (usize, usize),
    pub level: usize,
}

#[derive(Clone, Default)]
pub(crate) struct Folds {
    pub window: usize,
    pub all: Vec<Fold>,
    /// The option foldlevel, for the folds that go by it.
    pub least: usize,
    /// What each line says, if the lines make the folds.
    pub levels: Vec<Level>,
    /// The rows that have to be read again.
    pub stale: Option<Range<usize>>,
    /// Lines came or went, so that the folds are not those of the levels until they are made
    /// again.
    pub moved: bool,
    /// The settings that the folds were made with.
    pub made: super::super::folds::Made,
}

/// What to do with the folds at some rows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Turn {
    Open,
    Close,
}

impl Folds {
    pub fn is_empty(&self) -> bool {
        self.all.is_empty()
    }
    /// The folds that a row is in, from the one around all others, each with its first row.
    pub fn around(&self, row: usize) -> impl Iterator<Item = (usize, &Fold)> {
        let mut list = &self.all[..];
        let mut start = 0;
        std::iter::from_fn(move || {
            let fold = &list[at(list, row - start)?];
            start += fold.top;
            list = &fold.inner;
            Some((start, fold))
        })
    }
    pub fn level(&self, row: usize) -> usize {
        self.around(row).count()
    }
    fn is_closed(&self, fold: &Fold, depth: usize) -> bool {
        match fold.state {
            State::Open => false,
            State::Closed => true,
            State::ByLevel => depth >= self.least,
        }
    }
    /// The closed fold that hides a row, if it is not too small to be closed.
    pub fn closed(&self, row: usize, small: &dyn Fn(Range<usize>) -> bool) -> Option<Closed> {
        let mut folds = self.around(row).enumerate();
        let (depth, (start, fold)) = folds.find(|(depth, (start, fold))| {
            self.is_closed(fold, *depth) && !small(*start..start + fold.len)
        })?;
        Some(Closed {
            rows: (start, start + fold.len - 1),
            level: depth + 1,
        })
    }
    /// The lists of the folds that a row is in, one in the other, as places in them.
    fn way(&self, row: usize) -> Vec<usize> {
        let (mut list, mut start) = (&self.all, 0);
        let mut way = Vec::new();
        while let Some(at) = at(list, row - start) {
            way.push(at);
            start += list[at].top;
            list = &list[at].inner;
        }
        way
    }
    fn fold_mut(&mut self, way: &[usize]) -> &mut Fold {
        let mut fold = &mut self.all[way[0]];
        for &at in &way[1..] {
            fold = &mut fold.inner[at];
        }
        fold
    }
    /// The states of the folds that a row is in: whether each is closed.
    fn states(&self, row: usize) -> Vec<bool> {
        let folds = self.around(row).enumerate();
        folds
            .map(|(depth, (_, fold))| self.is_closed(fold, depth))
            .collect()
    }
    /// Whether one of the folds that a row is in is closed.
    pub fn hides(&self, row: usize) -> bool {
        let mut folds = self.around(row).enumerate();
        folds.any(|(depth, (_, fold))| self.is_closed(fold, depth))
    }
    /// Open or close as many folds at a row as a count says. Returns whether the row is in one.
    pub fn turn(&mut self, row: usize, turn: Turn, count: usize) -> bool {
        for _ in 0..count.max(1) {
            let way = self.way(row);
            if way.is_empty() {
                return false;
            }
            let states = self.states(row);
            let first = states.iter().position(|&closed| closed);
            let depth = match turn {
                Turn::Open => first,
                // The one that is around the first that is closed, or the last one.
                Turn::Close => first.unwrap_or(states.len()).checked_sub(1),
            };
            let Some(depth) = depth else {
                return true;
            };
            self.fold_mut(&way[..=depth]).state = match turn {
                Turn::Open => State::Open,
                Turn::Close => State::Closed,
            };
        }
        true
    }
    /// Open or close all folds that a row is in.
    pub fn turn_all(&mut self, row: usize, turn: Turn) -> bool {
        let way = self.way(row);
        for depth in 0..way.len() {
            self.fold_mut(&way[..=depth]).state = match turn {
                Turn::Open => State::Open,
                Turn::Close => State::Closed,
            };
        }
        !way.is_empty()
    }
    /// All folds are as foldlevel says.
    pub fn level_all(&mut self) {
        fn each(list: &mut [Fold]) {
            for fold in list {
                fold.state = State::ByLevel;
                each(&mut fold.inner);
            }
        }
        each(&mut self.all);
    }
    /// Whether a fold that a row is not in was opened by a command.
    pub fn is_opened(&self, row: usize) -> bool {
        fn any(all: &[Fold], row: Option<usize>) -> bool {
            all.iter().any(|fold| {
                let row = row.and_then(|row| row.checked_sub(fold.top));
                let row = row.filter(|&row| row < fold.len);
                row.is_none() && fold.state == State::Open || any(&fold.inner, row)
            })
        }
        any(&self.all, Some(row))
    }
    /// Those are as foldlevel says.
    pub fn close_others(&mut self, row: usize) {
        fn close(all: &mut [Fold], row: Option<usize>) {
            for fold in all {
                let row = row.and_then(|row| row.checked_sub(fold.top));
                let row = row.filter(|&row| row < fold.len);
                if row.is_none() {
                    fold.state = State::ByLevel;
                }
                close(&mut fold.inner, row);
            }
        }
        close(&mut self.all, Some(row));
    }

    /// How many folds are in each other at most.
    pub fn deepest(&self) -> usize {
        depth(&self.all)
    }
    /// Make a fold of some rows. One that it does not have whole is in it all the same. Returns
    /// whether that is not too deep.
    pub fn create(&mut self, rows: Range<usize>) -> bool {
        let (mut list, mut start, mut above) = (&mut self.all, 0, 0);
        let (mut top, mut end) = (rows.start, rows.end);
        while let Some(at) = at(list, top - start) {
            let fold = &list[at];
            if start + fold.end() < end || (start + fold.top, start + fold.end()) == (top, end) {
                break;
            }
            start += fold.top;
            above += 1;
            list = &mut list[at].inner;
        }
        (top, end) = (top - start, end - start);
        let first = list.partition_point(|fold| fold.end() <= top);
        let last = list.partition_point(|fold| fold.top < end);
        if above + depth(&list[first..last.max(first)]) >= DEEPEST_MADE {
            return false;
        }
        let mut inner: Vec<_> = list.drain(first..last.max(first)).collect();
        if let (Some(first), Some(last)) = (inner.first(), inner.last()) {
            (top, end) = (top.min(first.top), end.max(last.end()));
        }
        for fold in &mut inner {
            fold.top -= top;
        }
        let fold = Fold {
            top,
            len: end - top,
            state: State::Closed,
            inner,
        };
        list.insert(first, fold);
        true
    }
    /// The folds that zd and zD take away at some rows, each with its depth: at a row the closed
    /// one that hides it, or else the last one that it is in. It goes on after the end of that.
    pub fn at_rows(&self, rows: Range<usize>) -> Vec<(Range<usize>, usize)> {
        let mut found = Vec::new();
        let mut row = rows.start;
        while row < rows.end {
            let states = self.states(row);
            let depth = states.iter().position(|&closed| closed);
            let depth = depth.or(states.len().checked_sub(1));
            let fold = depth.and_then(|depth| Some((self.around(row).nth(depth)?, depth)));
            row = match fold {
                Some(((start, fold), depth)) => {
                    found.push((start..start + fold.len, depth));
                    start + fold.len
                }
                None => row + 1,
            };
        }
        found
    }
    /// Take those away. The folds in them go too, or one level up.
    pub fn delete(&mut self, gone: &[(Range<usize>, usize)], all: bool) {
        type Gone<'a> = std::iter::Peekable<std::slice::Iter<'a, (Range<usize>, usize)>>;
        fn each(list: &mut Vec<Fold>, start: usize, depth: usize, gone: &mut Gone, all: bool) {
            for mut fold in std::mem::take(list) {
                let rows = start + fold.top..start + fold.end();
                if gone
                    .next_if(|gone| gone.0 == rows && gone.1 == depth)
                    .is_none()
                {
                    // They are in the order of their rows.
                    if gone.peek().is_some_and(|gone| gone.0.start < rows.end) {
                        each(&mut fold.inner, rows.start, depth + 1, gone, all);
                    }
                    list.push(fold);
                } else if !all {
                    list.extend(fold.inner.into_iter().map(|mut inner| {
                        inner.top += fold.top;
                        inner
                    }));
                }
            }
        }
        each(&mut self.all, 0, 0, &mut gone.iter().peekable(), all);
        if !self.made.is_manual() {
            // Those of which the lines still tell come back.
            self.moved = true;
            self.stale.get_or_insert(0..0);
        }
    }

    /// Take the folds out that go along when rows move to before another one. Those that hold the
    /// rows and that place too stay.
    pub fn lift(&mut self, rows: &Range<usize>, to: usize) -> Vec<Fold> {
        let (mut list, mut start) = (&mut self.all, 0);
        while let Some(n) = at(list, rows.start - start).filter(|&n| {
            let (top, end) = (start + list[n].top, start + list[n].end());
            rows.end <= end && top < to && to < end
        }) {
            start += list[n].top;
            list = &mut list[n].inner;
        }
        let inside =
            |fold: &mut Fold| rows.start <= start + fold.top && start + fold.end() <= rows.end;
        let mut folds: Vec<Fold> = list.extract_if(.., inside).collect();
        for fold in &mut folds {
            fold.top = start + fold.top - rows.start;
        }
        folds
    }
    /// Put them back where the first of those rows is now, in the last fold that has these rows.
    pub fn put(&mut self, row: usize, folds: Vec<Fold>) {
        let (mut list, mut start) = (&mut self.all, 0);
        while let Some(n) = at(list, row - start) {
            start += list[n].top;
            list = &mut list[n].inner;
        }
        let place = list.partition_point(|fold| start + fold.top < row);
        list.splice(
            place..place,
            folds.into_iter().map(|mut fold| {
                fold.top += row - start;
                fold
            }),
        );
    }

    /// Lines went away.
    pub fn remove(&mut self, rows: Range<usize>) {
        fn each(list: &mut Vec<Fold>, rows: &Range<usize>) {
            let first = list.partition_point(|fold| fold.end() <= rows.start);
            let after = first + list[first..].partition_point(|fold| fold.top < rows.end);
            for fold in &mut list[after..] {
                fold.top -= rows.len();
            }
            for fold in &mut list[first..after] {
                let inside = rows.start.max(fold.top)..rows.end.min(fold.end());
                each(
                    &mut fold.inner,
                    &(inside.start - fold.top..inside.end - fold.top),
                );
                fold.len -= inside.len();
                fold.top = fold.top.min(rows.start);
            }
            list.extract_if(first..after, |fold| fold.len == 0)
                .for_each(drop);
        }
        each(&mut self.all, &rows);
        self.read_again(rows.start, rows.len(), 0);
    }
    /// Lines came.
    pub fn insert(&mut self, row: usize, count: usize) {
        fn each(list: &mut [Fold], row: usize, count: usize) {
            let first = list.partition_point(|fold| fold.end() <= row);
            for fold in &mut list[first..] {
                if fold.top >= row {
                    fold.top += count;
                } else {
                    fold.len += count;
                    each(&mut fold.inner, row - fold.top, count);
                }
            }
        }
        each(&mut self.all, row, count);
        self.read_again(row, 0, count);
    }
    /// Lines have another text.
    pub fn change(&mut self, rows: Range<usize>) {
        self.read_again(rows.start, rows.len(), rows.len());
    }
    fn read_again(&mut self, row: usize, gone: usize, new: usize) {
        if self.made.is_manual() {
            return;
        }
        if gone != new {
            self.moved = true;
            if row + gone <= self.levels.len() {
                let blank = std::iter::repeat_n(Level::default(), new);
                self.levels.splice(row..row + gone, blank);
            }
        }
        let rows = match self.stale.take() {
            Some(old) => {
                let end = match old.end > row + gone {
                    true => old.end - gone + new,
                    false => 0,
                };
                old.start.min(row)..end.max(row + new)
            }
            None => row..row + new,
        };
        self.stale = Some(rows);
    }

    /// Make the folds that the levels of the lines say. One that starts in a fold that was there
    /// at its level has the state of that one, and another is open in a fold that was opened.
    pub fn rebuild(&mut self) {
        // The folds that are open so far, each with its first row in the text.
        let mut open: Vec<Fold> = Vec::new();
        let mut all = Vec::new();
        let mut close = |open: &mut Vec<Fold>, to: usize, row: usize| {
            while open.len() > to {
                let Some(mut fold) = open.pop() else { break };
                fold.len = row - fold.top;
                let list = match open.last_mut() {
                    Some(outer) => {
                        fold.top -= outer.top;
                        &mut outer.inner
                    }
                    None => &mut all,
                };
                list.push(fold);
            }
        };
        for (row, level) in self.levels.iter().enumerate() {
            close(&mut open, level.joined.into(), row);
            while open.len() < level.level.into() {
                open.push(Fold {
                    top: row,
                    ..Fold::default()
                });
            }
        }
        // A block that has no end is something that was not understood, or that is not all typed.
        // It is no fold, and those in it are one level up.
        let unended = match self.made.ends_blocks() {
            true => self
                .levels
                .last()
                .map_or(0, |level| blocks::open(level.next).into()),
            false => 0,
        };
        close(&mut open, unended, self.levels.len());
        while let Some(fold) = open.pop() {
            let top = open.last().map_or(0, |outer| outer.top);
            let list = open.last_mut().map_or(&mut all, |outer| &mut outer.inner);
            list.extend(fold.inner.into_iter().map(|mut inner| {
                inner.top += fold.top - top;
                inner
            }));
        }
        let old = std::mem::replace(&mut self.all, all);
        inherit(&mut self.all, 0, State::ByLevel, (&old, 0));
    }
}

/// Give new folds the states of those that were there, as those of a list are that starts at a row.
fn inherit(list: &mut [Fold], start: usize, outer: State, (old, from): (&[Fold], usize)) {
    let mut before = None;
    for fold in list {
        let top = start + fold.top;
        // The one that its first row was in.
        let known = top.checked_sub(from).and_then(|row| at(old, row));
        let known = known.map(|at| &old[at]);
        // Measured: a new one is as the one above it is.
        fold.state = match (known, before, outer) {
            (Some(old), ..) => old.state,
            (None, Some(before), _) => before,
            (None, None, State::ByLevel) => State::ByLevel,
            (None, None, _) => State::Open,
        };
        before = Some(fold.state);
        let inner = known.map_or((&[][..], 0), |old| (&old.inner[..], from + old.top));
        inherit(&mut fold.inner, top, fold.state, inner);
    }
}

/// How many folds of a list are in each other at most.
fn depth(list: &[Fold]) -> usize {
    let inner = |fold: &Fold| 1 + depth(&fold.inner);
    list.iter().map(inner).max().unwrap_or(0)
}

/// The fold of a list that a row is in.
pub(crate) fn at(list: &[Fold], row: usize) -> Option<usize> {
    let at = list.partition_point(|fold| fold.end() <= row);
    list.get(at).filter(|fold| fold.top <= row).map(|_| at)
}
