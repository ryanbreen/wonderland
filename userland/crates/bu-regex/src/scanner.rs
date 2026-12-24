//! Repeated searches of short records. Transitions on ASCII bytes, or on all
//! where each is a character, come from one table lookup, and a search starts
//! only where a match can. A scanner that cannot settle a question says so,
//! and the search that can settle every question answers instead.
use super::{Assert, Captures, Context, Inst, Prog};
use bu_bytes::{Charset, Unit};
use std::{collections::HashMap, ops::Range, sync::Arc};

/// Entries of a transition table: the number of the next state, with this
/// bit if arriving there decides something.
const NOTED: u16 = 0x8000;
/// A match ends before the character of the transition.
const EARLY: u16 = 0x4000;
const FLAGS: u16 = NOTED | EARLY;
const UNKNOWN: u16 = 0;
/// The state that no text leads out of.
const DEAD: u16 = 1;
const LIMIT: usize = 2000;
/// The most instructions that the states of an automaton list in all. A long
/// interval has states that list every one of its characters.
const LISTED: usize = 1 << 20;
/// The kinds of character that assertions tell apart: those in words, and
/// among both kinds the malformed bytes.
const CLASSES: usize = 4;

#[derive(Clone, Default, PartialEq, Eq, Hash)]
struct State {
    /// The instructions that consume the next character, in program order, by
    /// the kind of that character. Only the first list is in use when no
    /// assertion asks for the kind.
    takers: [Vec<u32>; CLASSES],
    /// A match ends here if a character of this kind is next.
    accepts: [bool; CLASSES],
    /// A match ends here if the text does.
    accept_end: bool,
}

impl State {
    /// A match ends here, whatever is next.
    fn accept(&self) -> bool {
        self.accept_end && self.accepts == [true; CLASSES]
    }
    fn stuck(&self) -> bool {
        self.takers.iter().all(Vec::is_empty)
    }
    /// Nothing comes of this state but what it already says.
    fn last(&self) -> bool {
        self.stuck() && (self.accept() || !self.accept_end && self.accepts == [false; CLASSES])
    }
}

/// Where the matches of an automaton can start.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Starts {
    One,
    Every,
    /// Everywhere, in each line of a text for itself.
    Lines,
}

/// A lazily built automaton. The set of states is a function of the program,
/// and of where a match can start, and of nothing else.
struct Automaton {
    starts: Starts,
    /// Some assertion asks for the kind of a character.
    words: bool,
    /// By the byte that is a character. The entries of others stay unknown.
    rows: Vec<[u16; 256]>,
    states: Vec<Arc<State>>,
    ids: HashMap<Arc<State>, u16>,
    /// How many instructions the states list.
    listed: usize,
    /// The latest transitions on other characters.
    others: Vec<(u16, u16, u32)>,
    seen: Vec<bool>,
    /// Where a search starts: at the start of the text, and after a character
    /// of each kind.
    first: u16,
    later: [u16; CLASSES],
    /// Zero for the bytes that begin no match, once that is known.
    begins: [u8; 256],
}

const OTHERS: usize = 256;

impl Automaton {
    /// None if even the states where a search starts are too large.
    fn new(p: &Prog, starts: Starts) -> Option<Self> {
        let words = |inst: &Inst| {
            use Assert::{LineEnd, LineStart, TextEnd, TextStart};
            matches!(inst, Inst::Assert(a) if !matches!(a, LineStart | LineEnd | TextStart | TextEnd))
        };
        let mut a = Self {
            starts,
            words: p.insts.iter().any(words),
            rows: Vec::new(),
            states: Vec::new(),
            ids: HashMap::new(),
            listed: 0,
            others: vec![(0, 0, 0); OTHERS],
            seen: vec![false; p.insts.len()],
            first: 0,
            later: [0; CLASSES],
            begins: [1; 256],
        };
        // Number 0 is no state, and 1 is the dead one.
        a.rows.push([UNKNOWN; 256]);
        a.states.push(Arc::default());
        a.intern(State::default());
        let first = a.closure(p, &[0], None);
        a.first = a.intern(first)?;
        for class in 0..CLASSES {
            let later = a.closure(p, &[0], Some(class));
            a.later[class] = a.intern(later)?;
        }
        Some(a)
    }

    #[inline]
    fn class(&self, p: &Prog, unit: Unit) -> usize {
        if !self.words {
            return 0;
        }
        usize::from(p.word_edges.boundary_word(unit))
            | usize::from(matches!(unit, Unit::Invalid(_))) << 1
    }
    /// The kind of the character before POS, which is not the start.
    fn class_before(&self, p: &Prog, text: &[u8], pos: usize) -> usize {
        match p.charset.units(&text[..pos]).next_back() {
            Some(unit) if self.words => self.class(p, unit),
            _ => 0,
        }
    }

    /// What can happen at a place that is reached with PCS to run, after a
    /// character of kind PREV.
    fn closure(&mut self, p: &Prog, pcs: &[u32], prev: Option<usize>) -> State {
        // A character for each kind.
        const KINDS: [Unit; CLASSES] = [
            Unit::Scalar('.'),
            Unit::Scalar('a'),
            Unit::Invalid(0x80),
            Unit::Invalid(0xe9),
        ];
        let mut state = State::default();
        let kinds = if self.words { CLASSES } else { 1 };
        // Once through for each kind of character, and once for the end.
        for (kind, &unit) in KINDS.iter().chain([&KINDS[0]]).enumerate() {
            if kind > kinds {
                break;
            }
            let cx = Context {
                start: prev.is_none(),
                after_lf: false,
                after_word: prev.is_some_and(|c| c & 1 != 0),
                after_invalid: prev.is_some_and(|c| c & 2 != 0),
                policy: p.word_edges,
                next: (kind < kinds).then_some(unit),
            };
            self.seen.fill(false);
            let mut accept = false;
            let mut takers = Vec::new();
            let mut stack: Vec<u32> = pcs.to_vec();
            while let Some(pc) = stack.pop() {
                if std::mem::replace(&mut self.seen[pc as usize], true) {
                    continue;
                }
                match p.insts[pc as usize] {
                    Inst::Split(a, b) => stack.extend([a, b]),
                    Inst::Jmp(a) => stack.push(a),
                    Inst::Clear(..) | Inst::Save(_) => stack.push(pc + 1),
                    Inst::Assert(a) => {
                        if cx.holds(a, false, (true, true)) {
                            stack.push(pc + 1);
                        }
                    }
                    Inst::Match => accept = true,
                    _ => takers.push(pc),
                }
            }
            if kind == kinds {
                state.accept_end = accept;
            } else {
                takers.sort_unstable();
                state.takers[kind] = takers;
                state.accepts[kind] = accept;
            }
        }
        for kind in kinds..CLASSES {
            state.accepts[kind] = state.accepts[0];
        }
        state
    }

    /// The entry for STATE, or none if there are too many.
    fn intern(&mut self, state: State) -> Option<u16> {
        if let Some(&entry) = self.ids.get(&state) {
            return Some(entry);
        }
        let listed = self.listed + state.takers.iter().map(Vec::len).sum::<usize>();
        if self.states.len() >= LIMIT || listed > LISTED {
            return None;
        }
        self.listed = listed;
        let id = self.states.len() as u16;
        let noted = id == DEAD || state.accept() || state.stuck();
        let entry = if noted { id | NOTED } else { id };
        let state = Arc::new(state);
        self.states.push(Arc::clone(&state));
        self.rows.push([UNKNOWN; 256]);
        self.ids.insert(state, entry);
        Some(entry)
    }

    /// The entry after UNIT in state ID.
    #[cold]
    #[inline(never)]
    fn step(&mut self, p: &Prog, id: u16, unit: Unit) -> Option<u16> {
        let state = &self.states[usize::from(id)];
        let entry = if self.starts == Starts::Lines && unit == Unit::Scalar('\n') {
            // A line ends as a text does, and the next one starts like one.
            self.first | if state.accept_end { EARLY } else { 0 }
        } else {
            let class = self.class(p, unit);
            let early = !state.accept() && state.accepts[class];
            let mut pcs: Vec<u32> = state.takers[class]
                .iter()
                .filter(|&&pc| p.takes(p.insts[pc as usize], unit))
                .map(|pc| pc + 1)
                .collect();
            if self.starts != Starts::One {
                pcs.push(0);
            }
            let next = self.closure(p, &pcs, Some(class));
            self.intern(next)? | if early { EARLY } else { 0 }
        };
        match unit {
            Unit::Scalar(_) | Unit::Invalid(_)
                if unit.scalar().is_some_and(|c| c.is_ascii()) || p.charset == Charset::Bytes =>
            {
                let b = match unit {
                    Unit::Scalar(c) => c as usize,
                    Unit::Invalid(b) => usize::from(b),
                };
                self.rows[usize::from(id)][b] = entry;
                let nothing = match self.starts {
                    Starts::One => DEAD | NOTED,
                    _ => self.later[0],
                };
                if !self.words && id == self.later[0] & !FLAGS && entry == nothing {
                    self.begins[b] = 0;
                }
            }
            _ => {
                let (slot, number) = slot(id, unit);
                self.others[slot] = (id, entry, number);
            }
        }
        Some(entry)
    }

    /// The entry after the character at POS, and that character's width.
    #[inline]
    fn next(&mut self, p: &Prog, id: u16, text: &[u8], pos: usize) -> Option<(u16, usize)> {
        let b = text[pos];
        // Those of characters of more bytes are never known.
        let entry = self.rows[usize::from(id)][usize::from(b)];
        if entry != UNKNOWN {
            return Some((entry, 1));
        }
        let unit = p.charset.units(&text[pos..]).next()?;
        if b < 128 || p.charset == Charset::Bytes {
            return Some((self.step(p, id, unit)?, 1));
        }
        let (slot, number) = slot(id, unit);
        let (state, entry, last) = self.others[slot];
        if state == id && last == number {
            return Some((entry, unit.width()));
        }
        Some((self.step(p, id, unit)?, unit.width()))
    }

    /// The next place where a match may begin.
    #[inline]
    fn pass(&self, text: &[u8], mut pos: usize) -> usize {
        let begins = &self.begins;
        while let Some(block) = text[pos..].first_chunk::<8>() {
            if block.iter().fold(0, |any, &b| any | begins[usize::from(b)]) != 0 {
                break;
            }
            pos += block.len();
        }
        while pos < text.len() && begins[usize::from(text[pos])] == 0 {
            pos += 1;
        }
        pos
    }

    /// A place where it is known that a match ends, at FROM or later, or the
    /// length of the text if there is none. Not the leftmost end, but in the
    /// first line that has a match. A match in a line can also end at its end.
    fn end(&mut self, p: &Prog, text: &[u8], from: usize) -> Option<Option<usize>> {
        let mut entry = if from == 0 || self.starts == Starts::Lines {
            self.first
        } else {
            self.later[self.class_before(p, text, from)]
        };
        let idle = self.later[0] & !FLAGS;
        let mut pos = from;
        loop {
            // No line starts after the last end of a line.
            if pos == text.len() && self.starts == Starts::Lines && text.last() == Some(&b'\n') {
                return Some(None);
            }
            let mut id = entry & !FLAGS;
            if entry & NOTED != 0 {
                let state = &self.states[usize::from(id)];
                if state.accept() {
                    return Some(Some(pos));
                }
                // After a character in no word, a word can still start.
                if state.last() && !self.words {
                    if self.starts != Starts::Lines {
                        return Some(None);
                    }
                    // Nothing more can come of this line.
                    let Some(rest) = super::find_byte(&text[pos..], b'\n') else {
                        return Some(None);
                    };
                    pos += rest + 1;
                    entry = self.first;
                    continue;
                }
            }
            // Stay in the table while nothing is to be noted.
            if id == idle {
                pos = self.pass(text, pos);
            }
            for &b in &text[pos..] {
                let next = self.rows[usize::from(id)][usize::from(b)];
                // Neither unknown nor with a flag.
                if next.wrapping_sub(1) >= EARLY - 1 {
                    break;
                }
                id = next;
                pos += 1;
            }
            if pos == text.len() {
                // No line starts after the last end of a line.
                let line = self.starts != Starts::Lines || text.last() != Some(&b'\n');
                let hit = line && self.states[usize::from(id)].accept_end;
                return Some(hit.then_some(pos));
            }
            let (next, width) = self.next(p, id, text, pos)?;
            if next & EARLY != 0 {
                return Some(Some(pos));
            }
            entry = next;
            pos += width;
        }
    }
}

/// The place in the short list of transitions on other characters, and a
/// number for the character.
#[inline]
fn slot(id: u16, unit: Unit) -> (usize, u32) {
    let number = match unit {
        Unit::Scalar(c) => c as u32,
        Unit::Invalid(b) => 0x11_0000 + (u32::from(b) << 3),
    };
    ((number as usize ^ usize::from(id) << 4) % OTHERS, number)
}

/// What some attempts to match say.
enum Place {
    Found(Option<Range<usize>>),
    /// No match starts before here.
    Unsure(usize),
}

/// Buffers for finding groups.
#[derive(Default)]
struct Walk {
    /// The ASCII characters that each instruction consumes.
    takes: Vec<u128>,
    leads: Vec<Lead>,
    visited: Vec<u64>,
    /// Instructions, and the places in the text where they are run.
    trail: Vec<(u32, u32)>,
    /// The groups, as far as the way to them is settled and off the trail.
    caps: Captures,
    starts: Vec<u32>,
    choices: Vec<(u32, u32, u32)>,
}

/// The automaton in SLOT, which the first search makes.
#[inline]
fn ready<'a>(
    slot: &'a mut Option<Automaton>,
    p: &Prog,
    starts: Starts,
) -> Option<&'a mut Automaton> {
    if slot.is_none() {
        *slot = Automaton::new(p, starts);
    }
    slot.as_mut()
}

pub(super) struct Scanner {
    /// There are more states than it can hold.
    pub(super) full: bool,
    any: Option<Automaton>,
    lines: Option<Automaton>,
    longest: Option<Automaton>,
    /// The latest search made attempts, and there was no match.
    barren: bool,
    walk: Walk,
}

impl Scanner {
    /// None if the program asks for more than a set of states can tell.
    pub(super) fn new(p: &Prog) -> Option<Self> {
        if p.backrefs || p.fragments || p.newline {
            return None;
        }
        Some(Self {
            full: false,
            any: None,
            lines: None,
            longest: None,
            barren: false,
            walk: Walk::default(),
        })
    }

    /// Whether P, which this scanner was made for, matches in TEXT at FROM or
    /// later.
    pub(super) fn is_match(&mut self, p: &Prog, text: &[u8], from: usize) -> Option<bool> {
        let a = ready(&mut self.any, p, Starts::Every);
        let end = a.and_then(|a| a.end(p, text, from));
        self.full |= end.is_none();
        Some(end?.is_some())
    }

    /// A place in the first line of TEXT with a match, where FROM is the
    /// start of a line. It can be the end of that line.
    pub(super) fn line(&mut self, p: &Prog, text: &[u8], from: usize) -> Option<Option<usize>> {
        let a = ready(&mut self.lines, p, Starts::Lines);
        let end = a.and_then(|a| a.end(p, text, from));
        self.full |= end.is_none();
        end
    }

    /// The end of the longest match that starts at START, and how far the
    /// search went.
    #[inline]
    fn longest(
        a: &mut Automaton,
        p: &Prog,
        text: &[u8],
        start: usize,
        mut entry: u16,
    ) -> Option<(Option<usize>, usize)> {
        let mut pos = start;
        let mut end = None;
        loop {
            let id = entry & !FLAGS;
            if entry & NOTED != 0 {
                let state = &a.states[usize::from(id)];
                if state.last() {
                    return Some((if state.accept() { Some(pos) } else { end }, pos));
                }
            }
            // Many texts leave a state for itself.
            let (row, stay) = (&a.rows[usize::from(id)], entry & !EARLY);
            while text.get(pos).is_some_and(|&b| row[usize::from(b)] == stay) {
                pos += 1;
            }
            if entry & NOTED != 0 && a.states[usize::from(id)].accept() {
                end = Some(pos);
            }
            if pos == text.len() {
                if a.states[usize::from(id)].accept_end {
                    end = Some(pos);
                }
                return Some((end, pos));
            }
            let (next, width) = a.next(p, id, text, pos)?;
            if next & EARLY != 0 {
                end = Some(pos);
            }
            entry = next;
            pos += width;
        }
    }

    /// The leftmost longest match at FROM or later. None if this takes too
    /// many attempts.
    pub(super) fn find_at(
        &mut self,
        p: &Prog,
        text: &[u8],
        from: usize,
    ) -> Option<Option<Range<usize>>> {
        let mut from = from;
        let mut a = ready(&mut self.longest, p, Starts::One);
        // Attempts that fail are likely to go on failing. One pass tells
        // whether any will not. After a text that had no match, it goes first.
        if let Some(a) = a.as_deref_mut().filter(|_| !self.barren) {
            match Self::leftmost(a, p, text, from, 2) {
                Some(Place::Found(found)) => return Some(found),
                Some(Place::Unsure(pos)) => {
                    self.barren = true;
                    from = pos;
                }
                None => {}
            }
        }
        if self.barren {
            let any = ready(&mut self.any, p, Starts::Every);
            if let Some(None) = any.and_then(|any| any.end(p, text, from)) {
                return Some(None);
            }
            self.barren = false;
        }
        match a.and_then(|a| Self::leftmost(a, p, text, from, usize::MAX)) {
            Some(Place::Found(found)) => Some(found),
            // Another search costs less than the attempts did.
            _ => match self.is_match(p, text, from)? {
                true => None,
                false => Some(None),
            },
        }
    }
    fn leftmost(
        a: &mut Automaton,
        p: &Prog,
        text: &[u8],
        from: usize,
        mut attempts: usize,
    ) -> Option<Place> {
        let found = |span| Some(Place::Found(span));
        let mut pos = from;
        let mut work = 0;
        let mut class = 0;
        if from == 0 {
            if let (Some(end), _) = Self::longest(a, p, text, 0, a.first)? {
                return found(Some(0..end));
            }
            match p.charset.units(text).next() {
                Some(c) => {
                    pos = c.width();
                    class = a.class(p, c);
                }
                None => return found(None),
            }
        } else if a.words {
            class = a.class_before(p, text, from);
        }
        if !a.words && a.states[usize::from(a.later[0] & !FLAGS)].last() {
            let empty = a.states[usize::from(a.later[0] & !FLAGS)].accept();
            return found(empty.then_some(pos..pos));
        }
        loop {
            let mut id = a.later[class] & !FLAGS;
            let empty = a.states[usize::from(id)].accept();
            // Pass the characters that begin no match.
            while !empty && pos < text.len() {
                if !a.words {
                    pos = a.pass(text, pos);
                    if pos == text.len() {
                        break;
                    }
                }
                let (next, width) = a.next(p, id, text, pos)?;
                if next != DEAD | NOTED {
                    break;
                }
                if a.words {
                    class = a.class(p, p.charset.units(&text[pos..]).next()?);
                    id = a.later[class] & !FLAGS;
                    if a.states[usize::from(id)].accept() {
                        pos += width;
                        break;
                    }
                }
                pos += width;
            }
            let (end, reached) = Self::longest(a, p, text, pos, a.later[class])?;
            if let Some(end) = end {
                return found(Some(pos..end));
            }
            if pos == text.len() {
                return found(None);
            }
            work += reached - pos;
            // The distance bounds what another search would cost.
            if work > 8 * (pos - from) + 256 {
                return None;
            }
            let unit = p.charset.units(&text[pos..]).next()?;
            class = a.class(p, unit);
            pos += unit.width();
            attempts -= 1;
            if attempts == 0 {
                return Some(Place::Unsure(pos));
            }
        }
    }

    /// The groups of the match at SPAN. With FIRST, they are those of the first
    /// way to match it, where the first target of each branch goes first.
    /// Without, the answer is None if there is more than one way, which takes a
    /// comparison.
    pub(super) fn captures(
        &mut self,
        p: &Prog,
        text: &[u8],
        span: Range<usize>,
        first: bool,
    ) -> Option<Captures> {
        let walk = &mut self.walk;
        if walk.takes.is_empty() {
            walk.takes = p.insts.iter().map(|&inst| ascii(p, inst)).collect();
            walk.leads = leads(p, &walk.takes);
        }
        walk.caps = vec![None; p.nsub + 1];
        walk.starts.clear();
        walk.starts.resize(p.nsub + 1, 0);
        walk.find(p, text, span, first)?;
        walk.settle(p);
        Some(std::mem::take(&mut walk.caps))
    }
}

/// The ASCII characters that INST consumes.
fn ascii(p: &Prog, inst: Inst) -> u128 {
    (0..128u8)
        .filter(|&b| p.takes(inst, Unit::Scalar(char::from(b))))
        .fold(0, |mask, b| mask | 1 << b)
}

/// What can come next at an instruction. A bit too many costs time alone.
#[derive(Clone, Copy, Default, PartialEq)]
struct Lead {
    ascii: u128,
    /// Characters outside ASCII.
    other: bool,
    /// The end of the match.
    end: bool,
}

fn leads(p: &Prog, takes: &[u128]) -> Vec<Lead> {
    let mut all = vec![Lead::default(); p.insts.len()];
    // Only a loop has to be gone through again.
    loop {
        let mut settled = true;
        for (pc, &inst) in p.insts.iter().enumerate().rev() {
            let lead = match inst {
                Inst::Split(a, b) => {
                    let (a, b) = (all[a as usize], all[b as usize]);
                    Lead {
                        ascii: a.ascii | b.ascii,
                        other: a.other | b.other,
                        end: a.end | b.end,
                    }
                }
                Inst::Jmp(a) => all[a as usize],
                Inst::Clear(..) | Inst::Save(_) | Inst::Assert(_) => all[pc + 1],
                Inst::Match => Lead {
                    end: true,
                    ..Default::default()
                },
                _ => Lead {
                    ascii: takes[pc],
                    other: !matches!(inst, Inst::Rune(Unit::Scalar(c)) if c.is_ascii() && !p.icase),
                    end: false,
                },
            };
            settled &= all[pc] == lead;
            all[pc] = lead;
        }
        if settled {
            return all;
        }
    }
}

/// How long a trail gets before its settled part goes, and how long it, or the
/// list of choices, can be at all. A repeat adds to them for every character.
const TRAIL: usize = if cfg!(test) { 4 } else { 1 << 12 };
const LONGEST: usize = 1 << 21;

impl Walk {
    /// Do what the trail does to groups, and start a new one.
    #[inline(never)]
    fn settle(&mut self, p: &Prog) {
        for (pc, pos) in self.trail.drain(..) {
            match p.insts[pc as usize] {
                Inst::Clear(a, b) => self.caps[a as usize..b as usize].fill(None),
                Inst::Save(k) if k % 2 == 0 => self.starts[k as usize / 2] = pos,
                Inst::Save(k) => {
                    let start = self.starts[k as usize / 2];
                    self.caps[k as usize / 2] = Some(start as usize..pos as usize);
                }
                _ => {}
            }
        }
    }

    /// Whether the code at PC can go on with NEXT, or with the end.
    #[inline]
    fn can(&self, pc: u32, next: Option<u8>) -> bool {
        let lead = &self.leads[pc as usize];
        match next {
            Some(b) if b < 128 => lead.ascii >> b & 1 != 0,
            Some(_) => lead.other,
            None => lead.end,
        }
    }

    /// Add to the trail. SETTLED says that there is no other way to come back
    /// to, nor one to compare with what is there. None if it gets too long.
    #[inline]
    fn push(&mut self, p: &Prog, place: (u32, u32), settled: bool) -> Option<()> {
        if self.trail.len() >= TRAIL {
            if settled {
                self.settle(p);
            } else if self.trail.len() >= LONGEST {
                return None;
            }
        }
        self.trail.push(place);
        Some(())
    }

    /// Leave a way to match SPAN in the trail: all of it, or with FIRST only
    /// what it does to groups. Settle the front of a long one.
    fn find(&mut self, p: &Prog, text: &[u8], span: Range<usize>, first: bool) -> Option<()> {
        let count = p.insts.len();
        let end = u32::try_from(span.end).ok()?;
        self.trail.clear();
        self.choices.clear();
        self.choices.push((0, span.start as u32, 0));
        // Until there is a choice, no place can be come to again but by a loop
        // that takes nothing, and that has a choice to leave it.
        let mut marks = false;
        let mut found: Option<Vec<(u32, u32)>> = None;
        let mut again = Vec::new();
        while let Some((mut pc, mut at, depth)) = self.choices.pop() {
            self.trail.truncate(depth as usize);
            loop {
                let next = (at < end).then(|| text[at as usize]);
                let inst = p.insts[pc as usize];
                if !marks {
                    if let Inst::Split(a, b) = inst {
                        marks = self.can(a, next) && self.can(b, next);
                    }
                    if marks {
                        let bits = (span.len() + 1) * count;
                        if bits > 1 << 23 {
                            return None;
                        }
                        self.visited.clear();
                        self.visited.resize(bits / 64 + 1, 0);
                    }
                }
                if marks {
                    let bit = (at as usize - span.start) * count + pc as usize;
                    if self.visited[bit / 64] >> (bit % 64) & 1 != 0 {
                        if !first {
                            again.push((pc, at));
                        }
                        break;
                    }
                    self.visited[bit / 64] |= 1 << (bit % 64);
                }
                if !first {
                    self.push(p, (pc, at), !marks)?;
                }
                match inst {
                    Inst::Match => {
                        if at == end {
                            if first {
                                return Some(());
                            }
                            if found.is_some() {
                                return None;
                            }
                            found = Some(self.trail.clone());
                        }
                        break;
                    }
                    Inst::Split(a, b) => match (self.can(a, next), self.can(b, next)) {
                        (true, true) => {
                            if self.choices.len() >= LONGEST {
                                return None;
                            }
                            self.choices.push((b, at, self.trail.len() as u32));
                            pc = a;
                        }
                        (true, false) => pc = a,
                        (false, true) => pc = b,
                        (false, false) => break,
                    },
                    Inst::Jmp(a) => pc = a,
                    Inst::Clear(..) | Inst::Save(_) => {
                        if first {
                            self.push(p, (pc, at), self.choices.is_empty())?;
                        }
                        pc += 1;
                    }
                    Inst::Assert(a) => {
                        let cx = Context::at(text, at as usize, p);
                        if !cx.holds(a, p.newline, (true, true)) {
                            break;
                        }
                        pc += 1;
                    }
                    inst => {
                        match next {
                            Some(b) if b < 128 => {
                                if self.takes[pc as usize] >> b & 1 == 0 {
                                    break;
                                }
                                at += 1;
                            }
                            Some(_) => {
                                let unit = p.charset.units(&text[at as usize..]).next()?;
                                if !p.takes(inst, unit) {
                                    break;
                                }
                                at += unit.width() as u32;
                            }
                            None => break,
                        }
                        pc += 1;
                    }
                }
            }
        }
        self.trail = found?;
        // Another way into a place on the path is another match.
        let joined = again.iter().any(|place| self.trail.contains(place));
        (!joined).then_some(())
    }
}

#[cfg(test)]
use super::{capture, dfa, Regex, WordEdges};

#[test]
fn a_scanner_agrees_with_the_regular_expression() {
    let mut settled = [0; 3];
    for pattern in [
        "a",
        "ab|c",
        "^a",
        "a$",
        "^a*$",
        "a*",
        "b*$",
        "(a|ab)(c|bcd)?",
        "[^a]b+",
        "(a*)(b*)",
        "((a)|b)+",
        "x*",
        "^",
        "$",
        "^$",
        "a.c",
        "é+",
        "[é-ü]b?",
        "(a+)(b+)$",
        "(^a|b)c",
        "(a|b)*c",
        "(.*)b(.*)",
        "((a?)|(b))*(ab|c)?",
        "((a|b)*|c)+",
        "(a*)+(b|ab)*",
        " +$",
        "(a?)(ab)?",
        "()a",
        "(a{2}|b){1,2}",
        r"\<a",
        r"a\>",
        r"\ba+\b",
        r"\Ba|b\B",
        r"\<",
        r"\>",
        r"\y(a|b)",
        r"(a|c)*\>.",
    ] {
        for (charset, policy) in [
            (Charset::Utf8, WordEdges::Ascii),
            (Charset::Utf8, WordEdges::Sed),
            (Charset::Utf8, WordEdges::Grep),
            (Charset::Bytes, WordEdges::Grep),
        ] {
            let options = super::Options {
                charset,
                word_edges: policy,
                ..Default::default()
            };
            let mut re = Regex::new(pattern, options).unwrap();
            if policy == WordEdges::Grep {
                re = Regex::union(vec![re], true, false).unwrap().regex;
            }
            let p = &re.0;
            let mut scanner = Scanner::new(p).unwrap();
            let mut x = 1u64;
            for _ in 0..400 {
                let mut text = Vec::new();
                x = x.wrapping_mul(6364136223846793005).wrapping_add(1);
                let mut bits = x >> 24;
                while bits > 1 {
                    let piece = ["a", "b", "c", "é", " ", "a", "b", "ü"][bits as usize & 7];
                    text.extend_from_slice(piece.as_bytes());
                    bits >>= 5;
                }
                if x >> 63 == 1 {
                    text.insert(text.len() / 2, 0xc3);
                }
                if let Some(hit) = scanner.is_match(p, &text, 0) {
                    assert_eq!(
                        hit,
                        re.find_bytes(&text).unwrap().is_some(),
                        "{pattern} {text:?}"
                    );
                    settled[0] += 1;
                }
                let mut from = 0;
                loop {
                    let expected = dfa::find(p, &text, from, (true, true));
                    if let Some(found) = scanner.find_at(p, &text, from) {
                        assert_eq!(found, expected, "{pattern} {text:?} {from}");
                        settled[1] += 1;
                    }
                    if let Some(span) = expected {
                        let expected =
                            capture::search(p, &text, from, false, (true, true)).unwrap();
                        if let Some(caps) = scanner.captures(p, &text, span.clone(), false) {
                            assert_eq!(Some(caps), expected, "{pattern} {text:?} {from}");
                            settled[2] += 1;
                        }
                        let expected = capture::search(p, &text, from, true, (true, true)).unwrap();
                        let caps = scanner.captures(p, &text, span, true);
                        assert_eq!(caps, expected, "{pattern} {text:?} {from}");
                    }
                    if from == text.len() {
                        break;
                    }
                    from += charset.first(&text[from..]);
                }
            }
        }
    }
    assert!(settled.iter().all(|&n| n > 5000), "{settled:?}");
    assert!(Scanner::new(&Regex::new(r"(a)\1", Default::default()).unwrap().0).is_none());
}

#[test]
fn long_intervals_do_not_fill_the_memory() {
    let text = vec![b'a'; 1900];
    for pattern in ["^.{1,32767}$", r"\b.{1,32767}\b"] {
        let re = Regex::new(pattern, Default::default()).unwrap();
        let mut scanner = Scanner::new(&re.0).unwrap();
        assert_eq!(scanner.is_match(&re.0, &text, 0), None);
        assert!(scanner.full);
        let a = scanner.any.unwrap();
        let lists = a.states.iter().flat_map(|state| &state.takers);
        assert!(lists.map(Vec::len).sum::<usize>() <= LISTED);
        assert_eq!(re.is_match_bytes(&text), Ok(true));
        assert_eq!(re.find_bytes(&text), Ok(Some(0..text.len())));
    }
    // Even the states where a search starts are too large together.
    let re = Regex::new(r"(.?.?.?.?.?.?){1,15000}(\b|^b)", Default::default()).unwrap();
    let mut scanner = Scanner::new(&re.0).unwrap();
    assert_eq!(scanner.find_at(&re.0, b"ab", 0), None);
    assert!(scanner.full);
    assert_eq!(re.find("ab"), Ok(Some(0..2)));
}

#[test]
fn the_groups_of_a_long_repeat_take_little_memory() {
    let text = vec![b'a'; 1 << 20];
    let end = text.len();
    for pattern in ["^(.)+$", "^((a)|b)*$", "(ab?)+"] {
        let re = Regex::new(pattern, Default::default()).unwrap();
        let mut scanner = Scanner::new(&re.0).unwrap();
        for first in [true, false] {
            let caps = scanner.captures(&re.0, &text, 0..end, first).unwrap();
            assert_eq!(caps[0], Some(0..end), "{pattern}");
            assert!(caps[1..].iter().all(|group| *group == Some(end - 1..end)));
            assert!(scanner.walk.trail.capacity() < 100, "{pattern}");
        }
    }
}

#[test]
fn many_failed_attempts_end_the_search() {
    let re = Regex::new("a*b", Default::default()).unwrap();
    let mut scanner = Scanner::new(&re.0).unwrap();
    let text = vec![b'a'; 1 << 20];
    assert_eq!(scanner.find_at(&re.0, &text, 0), Some(None));
    let re = Regex::new(" +$", Default::default()).unwrap();
    let mut scanner = Scanner::new(&re.0).unwrap();
    let mut text = vec![b' '; 1 << 20];
    text.extend(b"x ");
    assert_eq!(scanner.find_at(&re.0, &text, 0), None);
}

#[test]
fn a_scan_of_lines_finds_the_first_that_matches() {
    let mut x = 1u64;
    for pattern in [
        "a", "^a", "a$", "^$", "^", "$", "b*", "a.b", "^[^a]*$", "é", r"\<a", r"a\>", "^(a|b)c",
        "[^b]",
    ] {
        let re = Regex::new(pattern, Default::default()).unwrap();
        let mut scanner = Scanner::new(&re.0).unwrap();
        for _ in 0..300 {
            let mut text = Vec::new();
            x = x.wrapping_mul(6364136223846793005).wrapping_add(1);
            let mut bits = x >> 24;
            while bits > 1 {
                let piece = ["a", "b", "c", "é", "\n", " ", "\n", "a"][bits as usize & 7];
                text.extend_from_slice(piece.as_bytes());
                bits >>= 3;
            }
            if x >> 62 == 3 {
                text.insert(text.len() / 2, 0xc3);
            }
            let mut from = 0;
            while from < text.len() {
                let mut start = from;
                let expected = text[from..]
                    .split_inclusive(|&b| b == b'\n')
                    .find_map(|line| {
                        let range = start..start + line.len();
                        start = range.end;
                        let line = line.strip_suffix(b"\n").unwrap_or(line);
                        let hit = dfa::find(&re.0, line, 0, (true, true)).is_some();
                        hit.then_some(range)
                    });
                let place = scanner.line(&re.0, &text, from).unwrap();
                match (place, &expected) {
                    (Some(place), Some(line)) => {
                        let end = line.end - usize::from(text[line.end - 1] == b'\n');
                        assert!(
                            (line.start..=end).contains(&place),
                            "{pattern} {text:?} {from}"
                        );
                    }
                    _ => assert!(
                        place.is_none() && expected.is_none(),
                        "{pattern} {text:?} {from}"
                    ),
                }
                let rest = &text[from..];
                from += super::find_byte(rest, b'\n').map_or(rest.len(), |n| n + 1);
            }
        }
    }
}
