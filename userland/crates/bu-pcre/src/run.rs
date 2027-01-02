use super::straight::{Step, Straight};
use super::Captures;
use super::{class, Atom, Behind, Branches, Condition, Empty, Error, Look, Piece, Regex, Result, Verb};
use bu_bytes::{Charset, Unit};
use std::cell::Cell;
use std::collections::BTreeMap;
use std::ops::Range;

mod longest;
mod nearest;
pub use longest::longest;
pub use nearest::Way;

// The pending work is a linked stack in an arena. A choice keeps a pointer
// to its continuation, not a copy of the entire stack or capture array.
#[derive(Clone, Copy)]
enum Task<'a> {
    Seq(&'a [Piece]),
    Repeat(&'a Piece, usize, usize),
    Take(&'a Piece, usize),
    /// Give back a character that a greedy repeat took, down to this place.
    Give(&'a Piece, usize),
    /// Take one more character for a lazy repeat, which has this many.
    Grow(&'a Piece, usize),
    Close(usize, usize),
    /// A branch, and after a failure the ones after it.
    Branch(&'a Branches, usize),
    /// A branch of a lookbehind, from a number of characters back, which is this place.
    Back(&'a Look, usize, usize, usize),
    /// The same for a branch without a limit: from the nearest place where its text can start,
    /// at this one or before it. There the way back is at these nodes, or it is not begun.
    Nearest(&'a Look, usize, usize, Option<u64>),
    /// Settle all choices since there were this many.
    Cut(usize),
    /// The end of an assertion that holds, which goes back to where it started.
    Held {
        choices: Option<usize>,
        pos: usize,
    },
    /// The end of the text of a negative assertion, which fails.
    Denied(usize),
    /// Leave a call.
    Return,
    Restore(Levels),
    /// Go on, if the text is at this place.
    At(usize),
    /// The end of a match that must not be empty, there or anywhere.
    Not(usize, Empty),
    /// The end of a match where the longest one counts.
    End,
    /// A verb that the way back meets.
    Verb(Stop),
}
/// Where a verb sends the way back.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Stop {
    /// To the last choice.
    No,
    Then,
    /// To the next start.
    Prune,
    Skip(usize),
    /// To the end of the search.
    Commit,
}
/// How many choices were there where a verb has to stop: at the start of the innermost
/// call or assertion, and at the next branch of the innermost alternatives.
#[derive(Clone, Copy)]
struct Levels {
    all: u32,
    then: u32,
    /// The call that goes on, counted from 1.
    call: u32,
}
/// Above it is no level, so that a verb does not stop.
const MAX_LEVEL: u32 = u32::MAX - 1;
impl Default for Levels {
    fn default() -> Self {
        Self {
            all: u32::MAX,
            then: u32::MAX,
            call: 0,
        }
    }
}
/// Where a search by steps ended: before the first reference, at one that is not in the text
/// at this place, or behind it.
#[derive(Clone, Copy)]
enum Echo {
    Before,
    At(usize),
    Behind,
}
struct Call {
    id: usize,
    parent: Levels,
    slots: Vec<Option<Range<usize>>>,
}
enum Undo {
    Slot(usize, Option<Range<usize>>),
    Levels(Levels),
    Mark,
}
struct Choice<'a> {
    next: Task<'a>,
    tail: usize,
    len: usize,
    pos: usize,
    mark: usize,
    calls: usize,
}
#[derive(Default)]
struct Stack<'a> {
    frames: Vec<(Task<'a>, usize)>,
    top: usize,
    choices: Vec<Choice<'a>>,
    calls: Vec<Call>,
}
const MAX_SAVED: usize = 500_000;
// The most bits to keep about loops: 32 MiB.
const MAX_SEEN: usize = 1 << 28;
/// How many runs it remembers, which take less memory than those bits at most.
const MAX_RUNS: usize = 1 << 18;
impl<'a> Stack<'a> {
    fn push(&mut self, task: Task<'a>) {
        self.frames.push((task, self.top));
        self.top = self.frames.len();
    }
    fn pop(&mut self) -> Option<Task<'a>> {
        let i = self.top.checked_sub(1)?;
        let (task, tail) = self.frames[i];
        self.top = tail;
        let kept = self.choices.last().map_or(0, |c| c.len);
        self.frames.truncate(self.top.max(kept));
        Some(task)
    }
    /// How many choices there are, which is less than all that can be saved.
    fn level(&self) -> u32 {
        self.choices.len() as u32
    }
    fn save(&mut self, next: Task<'a>, pos: usize, mark: usize) {
        self.choices.push(Choice {
            next,
            tail: self.top,
            len: self.frames.len(),
            pos,
            mark,
            calls: self.calls.len(),
        });
    }
}
struct State<'t> {
    /// The branches of each group, if there are calls.
    groups: Vec<Option<&'t Branches>>,
    verbs: bool,
    levels: Levels,
    marks: Vec<(&'t [u8], usize)>,
    charset: Charset,
    text: &'t [u8],
    edges: (bool, bool),
    origin: usize,
    steps: usize,
    /// A bit for each place from the origin on and loop where its exit was tried.
    seen: Vec<u64>,
    loops: usize,
    /// The same for a loop over one character: the first and the last place of each run that it
    /// went over, by the loop and the first place.
    runs: BTreeMap<(usize, usize), usize>,
    /// The first step that was a run without an end, and where its last one began and ended.
    latest: Option<(*const Step, usize, usize)>,
    /// How far the steps came with the first reference.
    echo: Echo,
    // Slot zero records the current reported start (\K).
    slots: Vec<Option<Range<usize>>>,
    undo: Vec<Undo>,
    longest: longest::Longest,
    /// Where the last way back of a lookbehind without a limit came to nothing.
    lost: Vec<nearest::Lost>,
    /// The run of regional indicators that \y looked at last, whose number says where flags end.
    regions: &'t Cell<(usize, usize)>,
}

/// How far to go back for each branch of an assertion, if it looks behind.
fn widths(look: &Look) -> &[Behind] {
    let widths = look.behind.as_ref().and_then(|widths| widths.get());
    widths.map_or(&[], Vec::as_slice)
}

/// Note the branches of each group, the first one with each number.
pub(super) fn list<'a>(branches: &'a Branches, groups: &mut Vec<Option<&'a Branches>>) {
    for piece in branches.iter().flatten() {
        let mut inner = |branches| list(branches, groups);
        match &piece.atom {
            Atom::Group(branches, id) => {
                inner(branches);
                if let Some(id) = id {
                    groups[*id].get_or_insert(branches);
                }
            }
            Atom::Atomic(branches) => inner(branches),
            Atom::Look(look) => inner(&look.branches),
            Atom::Cond(condition, branches) => {
                if let Condition::Look(look) = condition {
                    inner(&look.branches);
                }
                inner(branches);
            }
            _ => {}
        }
    }
}

pub fn search<'t>(
    re: &'t Regex,
    text: &'t [u8],
    offset: usize,
    steps: usize,
    edges: (bool, bool),
    regions: &'t Cell<(usize, usize)>,
) -> Result<Option<Captures>> {
    let charset = re.charset;
    let mut state = State::new(re, text, offset, steps, edges, regions);
    let mut stack = Stack::default();
    let mut earliest = offset;
    let texted = re.straight.as_ref().and_then(|quick| quick.text.as_ref());
    if let Some(first) = texted {
        match first.find(text, offset) {
            Some(at) => earliest = at,
            None => return Ok(None),
        }
    }
    if let Some((literal, bound)) = &re.required {
        let mut at = earliest;
        if let ([class::Part::Literal(c)], class::Fold::None) = (&literal.parts[..], literal.fold) {
            // No other character has a byte of ASCII in it.
            if c.is_ascii() {
                match bu_bytes::find_byte(&text[at..], *c as u8) {
                    Some(n) => at += n,
                    None => return Ok(None),
                }
            }
        }
        loop {
            let Some(c) = state.after(at) else {
                return Ok(None);
            };
            if super::character(c, charset).is_some_and(|c| literal.matches(c)) {
                break;
            }
            at += c.width();
        }
        earliest = at.saturating_sub(*bound).max(earliest);
        while !charset.is_boundary(text, earliest) {
            earliest += 1;
        }
    }
    // Many searches of a text end before this.
    let slots = || {
        let mut slots = re.spare.take();
        slots.clear();
        slots.resize(re.groups + 1, None);
        slots
    };
    let leading = match re.branches.as_slice() {
        [seq] if !re.verbs => seq.first(),
        branches if re.verbs && re.optimize => character(branches),
        _ => None,
    };
    let mut first = None;
    let mut dot_star = None;
    if let Some(Piece {
        atom: Atom::Char(set),
        min,
        max,
        lazy,
        ..
    }) = leading
    {
        let plain = !re.verbs && re.not_empty == Empty::Nowhere;
        if *min > 0 && (2..usize::MAX).contains(max) && plain {
            state.slots = slots();
            return state.counted_prefix(set, *min, *max, *lazy, &re.branches[0][1..]);
        }
        if *min > 0 && re.verbs {
            first = Some(set);
        } else if *max == usize::MAX && !set.inverted && plain {
            if let [class::Part::Kind(k @ ('.' | 'n'))] = set.parts.as_slice() {
                dot_star = Some(*k);
            }
        }
    }
    // No match starts anywhere but at the start of the text.
    let fixed = |seq: &Vec<Piece>| match seq.first() {
        Some(piece) => matches!(piece.atom, Atom::Anchor('^', false) | Atom::Anchor('A', _)) && piece.min > 0,
        None => false,
    };
    let once = !re.verbs && re.branches.iter().all(fixed);
    let mut start = earliest;
    let mut straight = re.straight.as_ref();
    if straight.is_some() {
        state.steps = steps.min(text.len().saturating_mul(64).saturating_add(4096));
    }
    loop {
        if let Some(first) = texted {
            let Some(at) = first.find(text, start) else {
                break;
            };
            start = at;
        } else if let Some(starts) = &re.starts {
            let can = |at: usize| starts[usize::from(text[at])];
            if let Some(b) = re.lone {
                start = bu_bytes::find_byte(&text[start..], b).map_or(text.len(), |n| start + n);
            }
            match straight.and_then(|quick| quick.before.as_ref()) {
                Some(before) => {
                    let can = |at: usize| can(at) && (at == 0 || before[usize::from(text[at - 1])]);
                    start = (start..text.len())
                        .find(|&at| can(at))
                        .unwrap_or(text.len());
                }
                None => {
                    start = (start..text.len())
                        .find(|&at| can(at))
                        .unwrap_or(text.len())
                }
            }
            // The bytes of a character other than its first one are no start.
            if start == text.len() {
                break;
            } else if !charset.is_boundary(text, start) {
                start += 1;
                continue;
            }
        }
        if state.slots.is_empty() {
            state.slots = slots();
        }
        let next = start + state.after(start).map_or(1, Unit::width);
        // A leading .* tried every exit up to the next malformed
        // byte (or LF without dotall). Resume on the far side.
        let skipped = dot_star.is_some_and(|kind| {
            let prev = state.before(start);
            let prev = prev.and_then(|c| super::character(c, charset));
            start != offset && prev.is_some_and(|c| kind == '.' || c != '\n')
        }) || first.is_some_and(|set| {
            let c = state.after(start);
            !c.and_then(|c| super::character(c, charset))
                .is_some_and(|c| set.matches(c))
        });
        if skipped {
            state.tick()?;
            if next > text.len() {
                break;
            }
            start = next;
            continue;
        }
        if let Some(quick) = straight {
            match state.straight(quick, start) {
                Ok(Ok(end)) => return Ok(Some(state.finish(start, end))),
                Ok(Err(jump)) => {
                    start = jump.max(next);
                    if start > text.len() || once {
                        break;
                    }
                    continue;
                }
                // The other way remembers where it was, and may need fewer steps.
                Err(_) => {
                    straight = None;
                    state.steps = steps;
                    state.slots.fill(None);
                    state.undo.clear();
                }
            }
        }
        let mut resume = next;
        if re.not_empty == Empty::Anywhere || re.not_empty == Empty::AtStart && start == offset {
            stack.push(Task::Not(start, re.not_empty));
        }
        match state.run(Task::Branch(&re.branches, 0), start, &mut stack)? {
            Ok(end) => return Ok(Some(state.finish(start, end))),
            Err(Stop::Commit) => break,
            Err(Stop::Skip(pos)) => resume = resume.max(pos),
            Err(_) => {}
        }
        if resume > text.len() || once {
            break;
        }
        start = resume;
    }
    Ok(None)
}
/// The one character that every match starts with, if there is one. The search goes to it
/// before a verb at the start counts, as in the original.
fn character(branches: &[Vec<Piece>]) -> Option<&Piece> {
    let literal = |piece: &Piece| match &piece.atom {
        Atom::Char(set) => match set.parts.as_slice() {
            [class::Part::Literal(c)] if !set.inverted => Some((*c, set.fold)),
            _ => None,
        },
        _ => None,
    };
    fn skipped(piece: &Piece) -> bool {
        match &piece.atom {
            Atom::Verb(verb) => !matches!(verb, Verb::Accept | Verb::Fail),
            Atom::Group(branches, _) => branches.iter().flatten().all(skipped),
            atom => matches!(atom, Atom::Edge(..) | Atom::Reset | Atom::Look(_)),
        }
    }
    let mut found = None;
    for seq in branches {
        let piece = seq.iter().find(|piece| !skipped(piece))?;
        let first = match &piece.atom {
            _ if piece.min == 0 => return None,
            Atom::Group(branches, _) | Atom::Atomic(branches) => character(branches)?,
            _ => piece,
        };
        let c = literal(first)?;
        if found.is_some_and(|other| literal(other) != Some(c)) {
            return None;
        }
        found = Some(first);
    }
    found
}
impl Atom {
    /// Whether it matches at once, with no task of its own.
    fn is_plain(&self) -> bool {
        !matches!(
            self,
            Self::Group(..)
                | Self::Atomic(_)
                | Self::Look(_)
                | Self::Cond(..)
                | Self::Call(_)
                | Self::Verb(_)
        )
    }
}
impl<'a> State<'a> {
    fn new(
        re: &'a Regex,
        text: &'a [u8],
        offset: usize,
        steps: usize,
        edges: (bool, bool),
        regions: &'a Cell<(usize, usize)>,
    ) -> Self {
        let mut groups = Vec::new();
        if re.special {
            groups = vec![None; re.groups + 1];
            list(&re.branches, &mut groups);
            groups[0] = Some(&re.branches);
        }
        State {
            groups,
            verbs: re.verbs,
            levels: Levels::default(),
            marks: Vec::new(),
            charset: re.charset,
            text,
            edges,
            origin: offset,
            steps,
            seen: Vec::new(),
            loops: re.loops,
            runs: BTreeMap::new(),
            latest: None,
            echo: Echo::Before,
            slots: Vec::new(),
            undo: Vec::new(),
            longest: Default::default(),
            lost: Vec::new(),
            regions,
        }
    }
    fn finish(&mut self, start: usize, end: usize) -> Captures {
        let start = self.slots[0].as_ref().map_or(start, |r| r.start);
        self.slots[0] = Some(start..end);
        std::mem::take(&mut self.slots)
    }
    /// Match a pattern that never goes back from START. The result is the end of the
    /// match, or a place that the next match does not start before.
    fn straight(
        &mut self,
        straight: &'a Straight,
        start: usize,
    ) -> Result<std::result::Result<usize, usize>> {
        self.slots.fill(None);
        self.undo.clear();
        let mut run = None;
        self.echo = Echo::Before;
        let end = self.steps(&straight.steps, start, &mut run)?;
        if let (None, Some(run), true) = (end, run, straight.echo) {
            return Ok(Err(match self.echo {
                Echo::Before => run.max(start),
                // From a later start in the run, the reference is at this place as well, and has
                // to begin with what is at that start.
                Echo::At(place) => {
                    let next = start + 1..run.max(start + 1);
                    let first = self.text.get(place);
                    let found = first.and_then(|b| self.text[next.clone()].iter().position(|c| c == b));
                    found.map_or(next.end, |i| next.start + i)
                }
                Echo::Behind => start,
            }));
        }
        Ok(end.ok_or(run.filter(|_| straight.jump).unwrap_or(start)))
    }
    /// Go over STEPS from POS. RUN becomes the end of the first run of characters.
    fn steps(
        &mut self,
        steps: &'a [Step],
        mut pos: usize,
        run: &mut Option<usize>,
    ) -> Result<Option<usize>> {
        for (i, step) in steps.iter().enumerate() {
            match step {
                Step::Char(set, 1, 1) => {
                    self.tick()?;
                    let next = self.step(set, pos);
                    run.get_or_insert(next.unwrap_or(pos));
                    match next {
                        Some(next) => pos = next,
                        None => return Ok(None),
                    }
                }
                Step::Char(set, min, max) => {
                    let (from, mut count) = (pos, 0);
                    if *max == usize::MAX {
                        // From a place in the latest run, this one ends where that did.
                        if let Some((same, start, end)) = self.latest {
                            if std::ptr::eq(same, step) && start <= from && from < end {
                                pos = end;
                                count = self.charset.units(&self.text[from..end]).take(*min).count();
                            }
                        }
                        if pos == from {
                            pos += set.run(&self.text[from..]);
                            count = pos - from;
                        }
                    }
                    while count < *max {
                        let Some(next) = self.step(set, pos) else {
                            break;
                        };
                        pos = next;
                        count += 1;
                    }
                    if *max == usize::MAX && pos > from {
                        self.latest = Some((step, from, pos));
                    }
                    self.spend((pos - from) / 16 + 1)?;
                    run.get_or_insert(pos);
                    if count < *min {
                        return Ok(None);
                    }
                }
                Step::Lazy(set, min, max) => {
                    let mut count = 0;
                    loop {
                        self.tick()?;
                        if count >= *min {
                            if let Some(end) = self.steps(&steps[i + 1..], pos, &mut Some(0))? {
                                return Ok(Some(end));
                            }
                        }
                        match self.step(set, pos) {
                            Some(next) if count < *max => pos = next,
                            _ => return Ok(None),
                        }
                        count += 1;
                    }
                }
                // Nothing goes back to where it was not.
                Step::Atom(Atom::Reset) => self.slots[0] = Some(pos..pos),
                Step::Atom(atom) => {
                    let end = self.consume(atom, pos)?;
                    if let (Atom::Ref(..), Echo::Before) = (atom, self.echo) {
                        self.echo = end.map_or(Echo::At(pos), |_| Echo::Behind);
                    }
                    match end {
                        Some(end) => pos = end,
                        None => return Ok(None),
                    }
                }
                Step::Beside(side) => {
                    self.tick()?;
                    if side
                        .branches
                        .iter()
                        .any(|sets| self.beside(sets, side.behind, pos))
                        != side.positive
                    {
                        return Ok(None);
                    }
                }
                Step::Open(id) => self.slots[*id] = Some(pos..pos),
                Step::Close(id) => {
                    if let Some(span) = &mut self.slots[*id] {
                        span.end = pos
                    }
                }
            }
        }
        Ok(Some(pos))
    }
    /// The place after the character at POS, if it is in SET.
    fn step(&self, set: &class::Set, pos: usize) -> Option<usize> {
        let b = *self.text.get(pos)?;
        if b.is_ascii() {
            return set.has_ascii(b).then_some(pos + 1);
        }
        let c = self.after(pos)?;
        super::character(c, self.charset)
            .filter(|c| set.matches(*c))
            .map(|_| pos + c.width())
    }
    /// Whether the characters after POS, or before it, are in SETS.
    fn beside(&self, sets: &[class::Set], behind: bool, mut pos: usize) -> bool {
        if behind {
            return sets.iter().rev().all(|set| {
                let c = self.before(pos);
                pos -= c.map_or(0, Unit::width);
                let c = c.and_then(|c| super::character(c, self.charset));
                c.is_some_and(|c| set.matches(c))
            });
        }
        sets.iter().all(|set| match self.step(set, pos) {
            Some(next) => {
                pos = next;
                true
            }
            None => false,
        })
    }
    // For the first start in a run, try exits in quantifier order. Once
    // the window is full, shifting it one scalar exposes just one new exit.
    // A leading character set cannot capture or reset the match start,
    // so even a suffix with backreferences sees identical state at an
    // already failed exit. A failed run restores its own capture changes.
    fn counted_prefix(
        &mut self,
        set: &class::Set,
        min: usize,
        max: usize,
        lazy: bool,
        tail: &'a [Piece],
    ) -> Result<Option<Captures>> {
        let mut stack = Stack::default();
        let mut start = self.origin;
        let mut count = 0;
        let mut pos = start;
        loop {
            self.tick()?;
            let next = self.charset.units(&self.text[pos..]).next();
            let matched = match next {
                Some(c) if self.matches(set, c)? => {
                    pos += c.width();
                    count += 1;
                    true
                }
                _ => false,
            };
            if matched && count > max {
                start += self.charset.first(&self.text[start..]);
            }
            let try_exit = if matched {
                count >= max || (lazy && count >= min)
            } else {
                !lazy && (min..max).contains(&count)
            };
            if try_exit {
                // Lazy exits were visited as the window grew. Greedy
                // exits below max are due only at the first full window
                // or at the end of a shorter run.
                let mut exit = pos;
                let retries = if !lazy && count <= max {
                    count - min
                } else {
                    0
                };
                for i in 0..=retries {
                    if let Ok(end) = self.run(Task::Seq(tail), exit, &mut stack)? {
                        return Ok(Some(self.finish(start, end)));
                    }
                    if i < retries {
                        exit -= self
                            .charset
                            .units(&self.text[..exit])
                            .next_back()
                            .unwrap()
                            .width();
                    }
                }
            }
            if !matched {
                let Some(c) = next else { return Ok(None) };
                pos += c.width();
                start = pos;
                count = 0;
            }
        }
    }

    fn matches(&mut self, set: &class::Set, c: Unit) -> Result<bool> {
        self.steps = self
            .steps
            .checked_sub(set.parts.len())
            .ok_or(Error::Limit)?;
        Ok(super::character(c, self.charset).is_some_and(|c| set.matches(c)))
    }
    fn tick(&mut self) -> Result<()> {
        self.spend(1)
    }
    fn spend(&mut self, steps: usize) -> Result<()> {
        self.steps = self.steps.checked_sub(steps).ok_or(Error::Limit)?;
        Ok(())
    }
    fn set(&mut self, id: usize, span: Option<Range<usize>>) {
        let old = std::mem::replace(&mut self.slots[id], span);
        self.undo.push(Undo::Slot(id, old));
    }
    fn go(&mut self, levels: Levels) {
        let old = std::mem::replace(&mut self.levels, levels);
        self.undo.push(Undo::Levels(old));
    }
    fn restore(&mut self, mark: usize) {
        while self.undo.len() > mark {
            match self.undo.pop().unwrap() {
                Undo::Slot(id, old) => self.slots[id] = old,
                Undo::Levels(old) => self.levels = old,
                Undo::Mark => drop(self.marks.pop()),
            }
        }
    }

    // Nothing recurses: groups, assertions, calls, alternatives, and all loop counts are
    // tasks. The end is where the text matched, or where a verb sends the search.
    fn run(
        &mut self,
        task: Task<'a>,
        mut pos: usize,
        stack: &mut Stack<'a>,
    ) -> Result<std::result::Result<usize, Stop>> {
        use Task::*;
        let base = self.undo.len();
        stack.push(task);
        while let Some(task) = stack.pop() {
            self.tick()?;
            if stack.frames.len() + stack.choices.len() + self.undo.len() > MAX_SAVED {
                return Err(Error::Limit);
            }
            let mut stop = None;
            match task {
                Seq(mut seq) => {
                    while let Some((piece, tail)) = seq.split_first() {
                        let once = (piece.min, piece.max) == (1, 1);
                        if once && piece.atom.is_plain() {
                            self.tick()?;
                            let Some(end) = self.consume(&piece.atom, pos)? else {
                                stop = Some(Stop::No);
                                break;
                            };
                            pos = end;
                            seq = tail;
                            continue;
                        }
                        if !tail.is_empty() {
                            stack.push(Seq(tail))
                        }
                        if once {
                            stop = self.take(&piece.atom, &mut pos, stack)?;
                        } else {
                            stack.push(Repeat(piece, 0, pos));
                        }
                        break;
                    }
                }
                Repeat(p, 0, _) if (p.min, p.max) != (1, 1) && matches!(p.atom, Atom::Char(_)) => {
                    stop = self.span(p, &mut pos, stack)?;
                }
                // Once an unbounded loop can exit, its count no longer
                // matters. DFS can revisit this key only after failure:
                // another iteration advances or hits the empty guard.
                Repeat(p, n, prev)
                    if n >= p.min
                        && (n == 0 || prev != pos)
                        && p.memo.is_some_and(|id| self.revisited(id, pos)) =>
                {
                    stop = Some(Stop::No)
                }
                Give(p, least) => {
                    // Go on to a place where the character after the repeat is.
                    let after = match stack.top.checked_sub(1).map(|i| stack.frames[i].0) {
                        Some(Seq([piece, ..])) if piece.min > 0 => match &piece.atom {
                            Atom::Char(set) => Some(set),
                            _ => None,
                        },
                        _ => None,
                    };
                    match after.map(|set| set.last(&self.text[least..pos])) {
                        Some(None) => pos = least,
                        Some(Some(last)) => {
                            pos = least + last + 1;
                            pos -= self.before(pos).map_or(0, Unit::width);
                        }
                        None => pos -= self.before(pos).map_or(0, Unit::width),
                    }
                    if pos > least {
                        stack.save(Give(p, least), pos, self.undo.len());
                    }
                }
                Grow(p, n) => stop = self.grow(p, n, &mut pos, stack)?,
                Repeat(p, n, prev) => {
                    if n < p.min {
                        stack.push(Take(p, n))
                    } else if p.max != usize::MAX && n < p.max
                        || p.max == usize::MAX && (n == 0 || prev != pos)
                    {
                        let (first, second) = if p.lazy {
                            (Seq(&[]), Take(p, n))
                        } else {
                            (Take(p, n), Seq(&[]))
                        };
                        stack.save(second, pos, self.undo.len());
                        stack.push(first);
                    }
                }
                Close(id, start) => self.set(id, Some(start..pos)),
                Branch(branches, i) => {
                    if i + 1 < branches.len() {
                        stack.save(Branch(branches, i + 1), pos, self.undo.len());
                    }
                    if self.verbs && branches.len() > 1 {
                        let then = stack.level();
                        self.go(Levels {
                            then,
                            ..self.levels
                        });
                    }
                    stack.push(Seq(&branches[i]));
                }
                Back(look, i, count, from) => {
                    self.tick()?;
                    let Behind::Within(least, _) = widths(look)[i] else {
                        unreachable!("a branch with a limit")
                    };
                    if count > least {
                        // One character less is one character on.
                        let next = from + self.charset.first(&self.text[from..]);
                        stack.save(Back(look, i, count - 1, next), pos, self.undo.len());
                    } else if let Some(next) = self.back(look, i + 1, pos) {
                        stack.save(next, pos, self.undo.len());
                    }
                    if count < least {
                        stop = Some(Stop::No);
                    }
                    stack.push(At(pos));
                    pos = from;
                    stack.push(Seq(&look.branches[i]));
                }
                Nearest(look, i, from, nodes) => {
                    let Behind::Nearest(way) = &widths(look)[i] else {
                        unreachable!("a branch without a limit")
                    };
                    if nodes.is_none() {
                        if let Some(next) = self.back(look, i + 1, pos) {
                            stack.save(next, pos, self.undo.len());
                        }
                    }
                    match self.nearest(way, from, nodes)? {
                        // Its text is there, and has no more to say.
                        Some(_) if way.exact && !self.verbs => {}
                        Some((from, nodes)) => {
                            if nodes != 0 {
                                let next = Nearest(look, i, from, Some(nodes));
                                stack.save(next, pos, self.undo.len());
                            }
                            stack.push(At(pos));
                            pos = from;
                            stack.push(Seq(&look.branches[i]));
                        }
                        None => stop = Some(Stop::No),
                    }
                }
                Cut(choices) => stack.choices.truncate(choices),
                Held { choices, pos: from } => {
                    if let Some(choices) = choices {
                        stack.choices.truncate(choices);
                    }
                    pos = from;
                }
                Denied(choices) => {
                    stack.choices.truncate(choices);
                    stop = Some(Stop::No);
                }
                Return => {
                    let call = &mut stack.calls[self.levels.call as usize - 1];
                    for id in 1..self.slots.len() {
                        if self.slots[id] != call.slots[id] {
                            self.set(id, call.slots[id].clone());
                        }
                    }
                    self.go(call.parent);
                }
                Restore(levels) => self.go(levels),
                At(place) => stop = (pos != place).then_some(Stop::No),
                Not(start, empty) => {
                    // The place where \K left the start of the match.
                    let reset = self.slots[0].as_ref().map_or(start, |r| r.start);
                    let counts = pos != reset || empty == Empty::AtStart && reset != start;
                    stop = (!counts).then_some(Stop::No);
                }
                End => stop = (!self.ended(pos)).then_some(Stop::No),
                Verb(verb) => stop = Some(verb),
                Take(p, n) => {
                    if n + 1 < p.max {
                        stack.push(Repeat(p, n + 1, pos))
                    }
                    stop = self.take(&p.atom, &mut pos, stack)?;
                }
            };
            if let Some(stop) = stop {
                // A verb ends an assertion or a call and not the search.
                match (stop, self.levels) {
                    (Stop::No, _) => {}
                    (
                        Stop::Then,
                        Levels {
                            then: level @ 0..=MAX_LEVEL,
                            ..
                        },
                    )
                    | (
                        _,
                        Levels {
                            all: level @ 0..=MAX_LEVEL,
                            ..
                        },
                    ) => stack.choices.truncate(level as usize),
                    _ => {
                        stack.choices.clear();
                        stack.frames.clear();
                        stack.calls.clear();
                        stack.top = 0;
                        self.restore(base);
                        return Ok(Err(stop));
                    }
                }
                if let Some(c) = stack.choices.pop() {
                    self.restore(c.mark);
                    stack.frames.truncate(c.len);
                    stack.calls.truncate(c.calls);
                    stack.top = c.tail;
                    stack.push(c.next);
                    pos = c.pos;
                } else {
                    // The next unanchored attempt reuses the allocation
                    // but must not inherit this failed branch's suffix.
                    stack.frames.clear();
                    stack.calls.clear();
                    stack.top = 0;
                    self.restore(base);
                    return Ok(Err(Stop::No));
                }
            }
        }
        Ok(Ok(pos))
    }

    /// Match a character as often as its piece says.
    fn span(
        &mut self,
        p: &'a Piece,
        pos: &mut usize,
        stack: &mut Stack<'a>,
    ) -> Result<Option<Stop>> {
        for _ in 0..p.min {
            self.tick()?;
            match self.consume(&p.atom, *pos)? {
                Some(end) => *pos = end,
                None => return Ok(Some(Stop::No)),
            }
        }
        if p.lazy {
            return self.settle(p, p.min, pos, stack);
        }
        // No exit is tried twice at a place that an earlier start came to.
        let least = *pos;
        if p.max == usize::MAX
            && self.runs.len() < MAX_RUNS
            && self.charset.is_boundary(self.text, least)
        {
            let mut limit = None;
            if let Some(id) = p.memo {
                let before = self.runs.range((id, 0)..=(id, least)).next_back();
                if before.is_some_and(|(_, &last)| last >= least) {
                    return Ok(Some(Stop::No));
                }
                let next = self.runs.range((id, least)..=(id, usize::MAX)).next();
                limit = next.map(|(&(_, first), &last)| (first, last));
            }
            let end = limit.map_or(self.text.len(), |(first, _)| first);
            loop {
                if let Atom::Char(set) = &p.atom {
                    let run = set.run(&self.text[*pos..end]);
                    self.spend(run)?;
                    *pos += run;
                }
                if limit.is_some() && *pos >= end {
                    break;
                }
                self.tick()?;
                match self.consume(&p.atom, *pos)? {
                    Some(end) => *pos = end,
                    None => break,
                }
            }
            let mut last = *pos;
            if let Some((first, end)) = limit.filter(|_| *pos >= end) {
                // That run goes on where this one came to it.
                self.runs.remove(&(p.memo.unwrap_or(0), first));
                *pos -= self.before(*pos).map_or(0, Unit::width);
                last = end;
            }
            match p.memo {
                // A bit says enough of a run without a character.
                Some(id) if last == least => {
                    if self.revisited(id, least) {
                        return Ok(Some(Stop::No));
                    }
                }
                Some(id) => {
                    self.runs.insert((id, least), last);
                }
                None => {}
            }
            if *pos > least {
                stack.save(Task::Give(p, least), *pos, self.undo.len());
            }
            return Ok(None);
        }
        let mut last = None;
        let mut n = p.min;
        while !p.memo.is_some_and(|id| self.revisited(id, *pos)) {
            last = Some(*pos);
            self.tick()?;
            match self.consume(&p.atom, *pos)? {
                Some(end) if n < p.max => *pos = end,
                _ => break,
            }
            n += 1;
        }
        let Some(last) = last else {
            return Ok(Some(Stop::No));
        };
        *pos = last;
        if last > least {
            stack.save(Task::Give(p, least), last, self.undo.len());
        }
        Ok(None)
    }
    fn grow(
        &mut self,
        p: &'a Piece,
        n: usize,
        pos: &mut usize,
        stack: &mut Stack<'a>,
    ) -> Result<Option<Stop>> {
        match self.consume(&p.atom, *pos)? {
            Some(end) => *pos = end,
            None => return Ok(Some(Stop::No)),
        }
        self.settle(p, n + 1, pos, stack)
    }
    /// Leave a lazy repeat, and take one more character after a failure.
    fn settle(
        &mut self,
        p: &'a Piece,
        n: usize,
        pos: &mut usize,
        stack: &mut Stack<'a>,
    ) -> Result<Option<Stop>> {
        if p.memo.is_some_and(|id| self.revisited(id, *pos)) {
            return Ok(Some(Stop::No));
        }
        if n < p.max {
            stack.save(Task::Grow(p, n), *pos, self.undo.len());
        }
        Ok(None)
    }

    /// Match an atom once, or put on the stack what does.
    fn take(
        &mut self,
        atom: &'a Atom,
        pos: &mut usize,
        stack: &mut Stack<'a>,
    ) -> Result<Option<Stop>> {
        match atom {
            Atom::Group(branches, id) => {
                if let Some(id) = id {
                    stack.push(Task::Close(*id, *pos))
                }
                self.branch(branches, stack);
            }
            Atom::Atomic(branches) => {
                stack.push(Task::Cut(stack.choices.len()));
                self.branch(branches, stack);
            }
            Atom::Look(look) => self.look(look, look.positive, !look.positive, *pos, stack),
            Atom::Cond(condition, branches) => {
                let holds = match condition {
                    Condition::Group(ids) => ids.iter().any(|&id| self.slots[id].is_some()),
                    Condition::Called(ids) => {
                        let call = self.levels.call.checked_sub(1);
                        let call = call.map(|i| stack.calls[i as usize].id);
                        call.is_some_and(|id| ids.as_ref().is_none_or(|ids| ids.contains(&id)))
                    }
                    Condition::Always(holds) => *holds,
                    Condition::Define => return Ok(None),
                    Condition::Look(look) => {
                        // The second branch waits behind the assertion.
                        let level = stack.choices.len();
                        let (yes, no) = if look.positive {
                            (branches.first(), branches.get(1))
                        } else {
                            (branches.get(1), branches.first())
                        };
                        let task = |seq: Option<&'a Vec<Piece>>| Task::Seq(seq.map_or(&[], |s| s));
                        stack.save(task(no), *pos, self.undo.len());
                        stack.push(task(yes));
                        stack.push(Task::Cut(level));
                        self.look(look, true, true, *pos, stack);
                        return Ok(None);
                    }
                };
                if let Some(seq) = branches.get(usize::from(!holds)) {
                    stack.push(Task::Seq(seq));
                }
            }
            Atom::Call(id) => {
                let mut parent = self.levels;
                while parent.call != 0 {
                    let call = &stack.calls[parent.call as usize - 1];
                    if call.slots[0] != Some(*pos..*pos) {
                        break;
                    } else if call.id == *id {
                        return Err(Error::Limit);
                    }
                    parent = call.parent;
                }
                self.steps = self
                    .steps
                    .checked_sub(self.slots.len())
                    .ok_or(Error::Limit)?;
                let mut slots = self.slots.clone();
                // The place of the call, as it is no use to know where the match starts.
                slots[0] = Some(*pos..*pos);
                stack.calls.push(Call {
                    id: *id,
                    parent: self.levels,
                    slots,
                });
                let level = stack.level();
                self.go(Levels {
                    all: level,
                    then: level,
                    call: stack.calls.len() as u32,
                });
                stack.push(Task::Return);
                let branches = self.groups[*id].expect("a group that is there");
                stack.push(Task::Branch(branches, 0));
            }
            Atom::Verb(verb) => {
                let stop = match verb {
                    Verb::Accept => {
                        self.accept(*pos, stack);
                        return Ok(None);
                    }
                    Verb::Fail => return Ok(Some(Stop::No)),
                    Verb::Mark(name) => {
                        self.marks.push((name, *pos));
                        self.undo.push(Undo::Mark);
                        return Ok(None);
                    }
                    Verb::Commit => Stop::Commit,
                    Verb::Prune => Stop::Prune,
                    Verb::Then => Stop::Then,
                    Verb::Skip(None) => Stop::Skip(*pos),
                    Verb::Skip(Some(name)) => {
                        let mark = self.marks.iter().rev().find(|mark| *mark.0 == **name);
                        match mark {
                            Some(&(_, pos)) => Stop::Skip(pos),
                            None => return Ok(None),
                        }
                    }
                };
                stack.save(Task::Verb(stop), *pos, self.undo.len());
            }
            _ => match self.consume(atom, *pos)? {
                Some(end) => *pos = end,
                None => return Ok(Some(Stop::No)),
            },
        }
        Ok(None)
    }

    fn branch(&mut self, branches: &'a Branches, stack: &mut Stack<'a>) {
        if self.verbs {
            stack.push(Task::Restore(self.levels));
        }
        stack.push(match branches.as_slice() {
            [seq] => Task::Seq(seq),
            _ => Task::Branch(branches, 0),
        });
    }

    /// Match an assertion. A negative one goes on at a choice that its text removes.
    /// What a verb inside does to the search stops at the start of a `closed` one.
    fn look(
        &mut self,
        look: &'a Look,
        positive: bool,
        closed: bool,
        pos: usize,
        stack: &mut Stack<'a>,
    ) {
        let choices = stack.choices.len();
        if !positive {
            stack.save(Task::Seq(&[]), pos, self.undo.len());
        }
        if self.verbs {
            stack.push(Task::Restore(self.levels));
        }
        stack.push(if positive {
            let choices = look.settled.then_some(choices);
            Task::Held { choices, pos }
        } else {
            Task::Denied(choices)
        });
        if self.verbs {
            let level = stack.level();
            self.go(Levels {
                all: if closed { level } else { self.levels.all },
                then: level,
                ..self.levels
            });
        }
        let back = self.back(look, 0, pos);
        stack.push(back.unwrap_or(Task::Branch(&look.branches, 0)));
    }
    /// What goes back from POS for a branch of a lookbehind, if there is one with this number.
    fn back(&mut self, look: &'a Look, i: usize, pos: usize) -> Option<Task<'a>> {
        Some(match widths(look).get(i)? {
            Behind::Within(_, most) => {
                let (count, from) = self.farthest(&look.branches[i], *most, pos);
                Task::Back(look, i, count, from)
            }
            Behind::Nearest(_) => Task::Nearest(look, i, pos, None),
        })
    }

    /// End the innermost assertion or call, or the whole match. The groups that are open
    /// end here too.
    fn accept(&mut self, pos: usize, stack: &mut Stack<'a>) {
        while let Some(task) = stack.pop() {
            match task {
                Task::Close(id, start) => self.set(id, Some(start..pos)),
                Task::Held { .. } | Task::Denied(_) | Task::Return | Task::Not(..) | Task::End => {
                    stack.push(task);
                    break;
                }
                _ => {}
            }
        }
    }

    /// How many characters there are to go back for a branch of a lookbehind that can be this
    /// long, and where that is. Where the character before POS cannot be its last one, it is none.
    fn farthest(&mut self, branch: &[Piece], most: usize, pos: usize) -> (usize, usize) {
        if let Some(Piece { atom: Atom::Char(set), min: 1.., .. }) = branch.last() {
            let last = self.before(pos).and_then(|c| super::character(c, self.charset));
            if !self.verbs && !last.is_some_and(|c| set.matches(c)) {
                return (0, pos);
            }
        }
        let mut before = self.charset.units(&self.text[..pos]);
        let (mut count, mut from) = (0, pos);
        while let Some(c) = before.next_back().filter(|_| count < most) {
            from -= c.width();
            count += 1;
        }
        // The next step says so if this was too much.
        self.steps = self.steps.saturating_sub(count);
        (count, from)
    }
    fn revisited(&mut self, id: usize, pos: usize) -> bool {
        // A search far into a long text needs no room for what is before it.
        let bit = (pos - self.origin) * self.loops + id;
        if bit / 64 >= self.seen.len() {
            if bit > MAX_SEEN {
                return false;
            }
            self.seen.resize(bit / 64 + 1, 0);
        }
        let word = &mut self.seen[bit / 64];
        let seen = *word >> (bit % 64) & 1 != 0;
        *word |= 1 << (bit % 64);
        seen
    }

    fn after(&self, pos: usize) -> Option<Unit> {
        match self.text.get(pos) {
            Some(b) if b.is_ascii() => Some(Unit::Scalar(char::from(*b))),
            Some(_) => self.charset.units(&self.text[pos..]).next(),
            None => None,
        }
    }
    fn before(&self, pos: usize) -> Option<Unit> {
        match self.text[..pos].last() {
            Some(b) if b.is_ascii() => Some(Unit::Scalar(char::from(*b))),
            _ => self.charset.units(&self.text[..pos]).next_back(),
        }
    }
    fn consume(&mut self, atom: &Atom, pos: usize) -> Result<Option<usize>> {
        if let (Atom::Char(set), Some(b)) = (atom, self.text.get(pos)) {
            if b.is_ascii() {
                return Ok(set.has_ascii(*b).then_some(pos + 1));
            }
        }
        let rest = &self.text[pos..];
        if let Atom::Ref(ids, class::Fold::None) = atom {
            // The same characters are the same bytes. Where those end inside of a character, as
            // after \C, the units are compared below.
            let span = ids.iter().find_map(|&id| self.slots[id].as_ref());
            let known = span.map(|span| &self.text[span.clone()]);
            let found = known.filter(|known| rest.first() == known.first() || known.is_empty());
            let found = found.filter(|known| rest.starts_with(known));
            let end = found.map(|known| pos + known.len());
            if end.is_none_or(|end| self.charset.is_boundary(self.text, end)) {
                return Ok(end);
            }
        }
        let next = self.after(pos);
        let prev = || self.before(pos);
        let mut end = pos;
        let ok = match atom {
            Atom::Char(set) => {
                let Some(c) = next else { return Ok(None) };
                end += c.width();
                self.matches(set, c)?
            }
            Atom::Invalid(b) => {
                end += 1;
                next == Some(Unit::Invalid(*b))
            }
            Atom::Byte => {
                end += 1;
                !rest.is_empty()
            }
            Atom::Cluster(clusters) => match clusters.first(rest, self.charset) {
                Some(size) => {
                    end += size;
                    true
                }
                None => false,
            },
            Atom::Newline(plain) => next.is_some_and(|c| {
                end += if rest.starts_with(b"\r\n") {
                    2
                } else {
                    c.width()
                };
                let c = super::character(c, self.charset);
                c.is_some_and(|c| class::vertical(c) && (!plain || matches!(c, '\n' | '\r')))
            }),
            Atom::Anchor(k, m) => match k {
                'A' => self.edges.0 && pos == 0,
                'G' => pos == self.origin,
                'z' => self.edges.1 && rest.is_empty(),
                // The text does not start with a line for a later search in it, as grep
                // asks PCRE2.
                '^' => {
                    self.edges.0 && pos == 0 && self.origin == 0
                        || *m && !rest.is_empty() && prev() == Some(Unit::Scalar('\n'))
                }
                // As grep -z asks, a LF at the end is no reason for `$` to hold before it.
                '$' | 'Z' => {
                    self.edges.1 && (rest.is_empty() || *k == 'Z' && rest == b"\n")
                        || *m && next == Some(Unit::Scalar('\n'))
                }
                _ => unreachable!(),
            },
            Atom::Edge(edge, word) => {
                let is_word = |c: Option<Unit>| {
                    let c = c.and_then(|c| super::character(c, self.charset));
                    c.is_some_and(|c| word.matches(c))
                };
                (is_word(prev()) != is_word(next)) == *edge
            }
            Atom::Seam(seam, clusters) => {
                let (parts, looked) = clusters.part(self.text, pos, self.charset, self.regions);
                self.spend(looked)?;
                parts == *seam
            }
            Atom::Reset => {
                self.set(0, Some(pos..pos));
                true
            }
            Atom::Ref(ids, fold) => {
                let Some(span) = ids.iter().find_map(|&id| self.slots[id].clone()) else {
                    return Ok(None);
                };
                let mut input = self.charset.units(rest);
                for c in self.charset.units(&self.text[span]) {
                    self.tick()?;
                    let Some(d) = input.next() else {
                        return Ok(None);
                    };
                    if !c.equal(d, |a, b| class::equal(a, b, *fold)) {
                        return Ok(None);
                    }
                    end += d.width();
                }
                true
            }
            _ => unreachable!("what a task does"),
        };
        Ok(ok.then_some(end))
    }
}
