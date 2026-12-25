use super::Captures;
use super::{class, Atom, Branches, Condition, Empty, Error, Look, Piece, Regex, Result, Verb};
use bu_bytes::{Charset, Unit};
use std::{collections::HashSet, ops::Range};

// The pending work is a linked stack in an arena. A choice keeps a pointer
// to its continuation, not a copy of the entire stack or capture array.
#[derive(Clone, Copy)]
enum Task<'a> {
    Seq(&'a [Piece]),
    Repeat(&'a Piece, usize, usize),
    Take(&'a Piece, usize),
    Close(usize, usize),
    /// A branch, and after a failure the ones after it.
    Branch(&'a Branches, usize),
    /// A branch of a lookbehind, from a number of characters back.
    Back(&'a Look, usize, usize),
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
    /// The end of a match that must not be empty.
    Not(usize),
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
#[derive(Clone, Copy, Default)]
struct Levels {
    all: Option<usize>,
    then: Option<usize>,
    /// The call that goes on, counted from 1.
    call: usize,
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
    seen: HashSet<(usize, usize)>,
    // Slot zero records the current reported start (\K).
    slots: Vec<Option<Range<usize>>>,
    undo: Vec<Undo>,
}

/// Note the branches of each group, the first one with each number.
fn list<'a>(branches: &'a Branches, groups: &mut Vec<Option<&'a Branches>>) {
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
) -> Result<Option<Captures>> {
    let charset = re.charset;
    let mut groups = Vec::new();
    if re.special {
        groups = vec![None; re.groups + 1];
        list(&re.branches, &mut groups);
        groups[0] = Some(&re.branches);
    }
    let mut state = State {
        groups,
        verbs: re.verbs,
        levels: Levels::default(),
        marks: Vec::new(),
        charset,
        text,
        edges,
        origin: offset,
        steps,
        seen: HashSet::new(),
        slots: vec![None; re.groups + 1],
        undo: Vec::new(),
    };
    let mut stack = Stack::default();
    let mut earliest = offset;
    if let Some((literal, fold, bound)) = re.required {
        let mut chars = charset.unit_indices(&text[offset..]);
        loop {
            let Some((i, c)) = chars.next() else {
                return Ok(None);
            };
            state.tick()?;
            if super::character(c, charset).is_some_and(|c| class::equal(literal, c, fold)) {
                earliest += i.saturating_sub(bound);
                while !charset.is_boundary(text, earliest) {
                    earliest += 1;
                }
                break;
            }
        }
    }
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
            return state.counted_prefix(set, *min, *max, *lazy, &re.branches[0][1..]);
        }
        if *min > 0 {
            first = Some(set);
        } else if *max == usize::MAX && !set.inverted && plain {
            if let [class::Part::Kind(k @ ('.' | 'n'))] = set.parts.as_slice() {
                dot_star = Some(*k);
            }
        }
    }
    let mut resume = 0;
    for start in charset
        .unit_indices(&text[earliest..])
        .map(|(i, _)| earliest + i)
        .chain([text.len()])
    {
        if start < resume {
            continue;
        }
        // A leading .* tried every exit up to the next malformed
        // byte (or LF without dotall). Resume on the far side.
        if let Some(kind) = dot_star {
            if start != offset {
                state.tick()?;
                let prev = charset.units(&text[..start]).next_back();
                let prev = prev.and_then(|c| super::character(c, charset));
                if prev.is_some_and(|c| kind == '.' || c != '\n') {
                    continue;
                }
            }
        }
        if let Some(set) = first {
            let Some(c) = charset.units(&text[start..]).next() else {
                break;
            };
            if !state.matches(set, c)? {
                continue;
            }
        }
        if re.not_empty == Empty::Anywhere || re.not_empty == Empty::AtStart && start == offset {
            stack.push(Task::Not(start));
        }
        match state.run(Task::Branch(&re.branches, 0), start, &mut stack)? {
            Ok(end) => return Ok(Some(state.finish(start, end))),
            Err(Stop::Commit) => break,
            Err(Stop::Skip(pos)) => resume = pos,
            Err(_) => {}
        }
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
impl<'a> State<'a> {
    fn finish(&mut self, start: usize, end: usize) -> Captures {
        let start = self.slots[0].as_ref().map_or(start, |r| r.start);
        self.slots[0] = Some(start..end);
        std::mem::take(&mut self.slots)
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
        self.steps = self.steps.checked_sub(1).ok_or(Error::Limit)?;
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
                Seq(seq) => {
                    if let Some((piece, tail)) = seq.split_first() {
                        if !tail.is_empty() {
                            stack.push(Seq(tail))
                        }
                        stack.push(Repeat(piece, 0, pos));
                    }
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
                        let then = Some(stack.choices.len());
                        self.go(Levels {
                            then,
                            ..self.levels
                        });
                    }
                    stack.push(Seq(&branches[i]));
                }
                Back(look, i, count) => {
                    let widths = look.behind.as_deref().unwrap_or_default();
                    if count > widths[i].0 {
                        stack.save(Back(look, i, count - 1), pos, self.undo.len());
                    } else if let Some(width) = widths.get(i + 1) {
                        stack.save(Back(look, i + 1, width.1), pos, self.undo.len());
                    }
                    stack.push(At(pos));
                    for _ in 0..count {
                        self.tick()?;
                        match self.charset.units(&self.text[..pos]).next_back() {
                            Some(c) => pos -= c.width(),
                            None => stop = Some(Stop::No),
                        }
                    }
                    stack.push(Seq(&look.branches[i]));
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
                    let call = &mut stack.calls[self.levels.call - 1];
                    for id in 1..self.slots.len() {
                        if self.slots[id] != call.slots[id] {
                            self.set(id, call.slots[id].clone());
                        }
                    }
                    self.go(call.parent);
                }
                Restore(levels) => self.go(levels),
                At(place) => stop = (pos != place).then_some(Stop::No),
                Not(start) => {
                    let start = self.slots[0].as_ref().map_or(start, |r| r.start);
                    stop = (pos == start).then_some(Stop::No);
                }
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
                            then: Some(level), ..
                        },
                    )
                    | (
                        _,
                        Levels {
                            all: Some(level), ..
                        },
                    ) => stack.choices.truncate(level),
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
                        let call = self.levels.call.checked_sub(1).map(|i| stack.calls[i].id);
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
                    let call = &stack.calls[parent.call - 1];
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
                let level = Some(stack.choices.len());
                self.go(Levels {
                    all: level,
                    then: level,
                    call: stack.calls.len(),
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
        stack.push(Task::Branch(branches, 0));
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
            let level = Some(stack.choices.len());
            self.go(Levels {
                all: if closed { level } else { self.levels.all },
                then: level,
                ..self.levels
            });
        }
        stack.push(match look.behind.as_deref() {
            Some(widths) => Task::Back(look, 0, widths[0].1),
            None => Task::Branch(&look.branches, 0),
        });
    }

    /// End the innermost assertion or call, or the whole match. The groups that are open
    /// end here too.
    fn accept(&mut self, pos: usize, stack: &mut Stack<'a>) {
        while let Some(task) = stack.pop() {
            match task {
                Task::Close(id, start) => self.set(id, Some(start..pos)),
                Task::Held { .. } | Task::Denied(_) | Task::Return | Task::Not(_) => {
                    stack.push(task);
                    break;
                }
                _ => {}
            }
        }
    }

    fn revisited(&mut self, id: usize, pos: usize) -> bool {
        if self.seen.len() < MAX_SAVED {
            !self.seen.insert((id, pos))
        } else {
            self.seen.contains(&(id, pos))
        }
    }

    fn consume(&mut self, atom: &Atom, pos: usize) -> Result<Option<usize>> {
        let rest = &self.text[pos..];
        let next = self.charset.units(rest).next();
        let prev = || self.charset.units(&self.text[..pos]).next_back();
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
