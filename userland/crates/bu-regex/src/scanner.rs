//! Repeated searches of short records. Transitions on ASCII bytes come from
//! one table lookup, and a search starts only where a match can. A scanner
//! that cannot settle a question says so, and the caller asks the regular
//! expression itself.
use super::{Assert, Captures, Context, Inst, Prog, Regex};
use bu_bytes::{ByteSlice, Unit};
use std::{collections::HashMap, ops::Range};

/// Entries of a transition table: the number of the next state, with this
/// bit if arriving there decides something.
const NOTED: u16 = 0x8000;
const UNKNOWN: u16 = 0;
/// The state that no text leads out of.
const DEAD: u16 = 1;
const LIMIT: usize = 2000;

#[derive(Default)]
struct State {
    /// The instructions that consume the next character, in program order.
    takers: Vec<u32>,
    /// A match ends here, or does if the text does.
    accept: bool,
    accept_end: bool,
}

/// A lazily built automaton. The set of states is a function of the program,
/// of whether a match can start at every character, and of nothing else.
struct Automaton {
    restart: bool,
    rows: Vec<[u16; 128]>,
    states: Vec<State>,
    ids: HashMap<(Vec<u32>, bool, bool), u16>,
    /// The latest transitions on other characters.
    others: Vec<(u16, u16, u32)>,
    seen: Vec<bool>,
    // Where a search starts: at the start of the text, and after it.
    first: u16,
    later: u16,
    /// Zero for the bytes that begin no match, once that is known.
    begins: [u8; 256],
}

const OTHERS: usize = 256;

impl Automaton {
    fn new(p: &Prog, restart: bool) -> Self {
        let mut a = Self {
            restart,
            rows: Vec::new(),
            states: Vec::new(),
            ids: HashMap::new(),
            others: vec![(0, 0, 0); OTHERS],
            seen: vec![false; p.insts.len()],
            first: 0,
            later: 0,
            begins: [1; 256],
        };
        // Number 0 is no state, and 1 is the dead one.
        a.rows.push([UNKNOWN; 128]);
        a.states.push(State::default());
        a.intern(State::default());
        let first = a.closure(p, &[0], true);
        a.first = a.intern(first).unwrap_or(0);
        let later = a.closure(p, &[0], false);
        a.later = a.intern(later).unwrap_or(0);
        a
    }

    /// What can happen at a place that is reached with PCS to run.
    fn closure(&mut self, p: &Prog, pcs: &[u32], start: bool) -> State {
        let mut state = State::default();
        // Once through for the middle of the text, and once for its end.
        for end in [false, true] {
            self.seen.fill(false);
            let mut stack: Vec<u32> = pcs.to_vec();
            while let Some(pc) = stack.pop() {
                if std::mem::replace(&mut self.seen[pc as usize], true) {
                    continue;
                }
                match p.insts[pc as usize] {
                    Inst::Split(a, b) => stack.extend([a, b]),
                    Inst::Jmp(a) => stack.push(a),
                    Inst::Clear(..) | Inst::Save(_) | Inst::Mark(_) => stack.push(pc + 1),
                    Inst::Assert(Assert::LineStart | Assert::TextStart) if start => {
                        stack.push(pc + 1);
                    }
                    Inst::Assert(Assert::LineEnd | Assert::TextEnd) if end => stack.push(pc + 1),
                    Inst::Assert(_) => {}
                    Inst::Match if end => state.accept_end = true,
                    Inst::Match => state.accept = true,
                    _ if !end => state.takers.push(pc),
                    _ => {}
                }
            }
        }
        state.takers.sort_unstable();
        state
    }

    /// The entry for STATE, or none if there are too many.
    fn intern(&mut self, state: State) -> Option<u16> {
        let key = (state.takers.clone(), state.accept, state.accept_end);
        if let Some(&id) = self.ids.get(&key) {
            return Some(id);
        }
        if self.states.len() >= LIMIT {
            return None;
        }
        let id = self.states.len() as u16;
        let noted = id == DEAD || state.accept || state.takers.is_empty();
        let entry = if noted { id | NOTED } else { id };
        self.states.push(state);
        self.rows.push([UNKNOWN; 128]);
        self.ids.insert(key, entry);
        Some(entry)
    }

    /// The entry after UNIT in state ID.
    #[cold]
    #[inline(never)]
    fn step(&mut self, p: &Prog, id: u16, unit: Unit) -> Option<u16> {
        let ascii = match unit {
            Unit::Scalar(c) if c.is_ascii() => Some(c as usize),
            _ => None,
        };
        let mut pcs: Vec<u32> = self.states[usize::from(id)]
            .takers
            .iter()
            .filter(|&&pc| p.takes(p.insts[pc as usize], unit))
            .map(|pc| pc + 1)
            .collect();
        if self.restart {
            pcs.push(0);
        }
        let next = self.closure(p, &pcs, false);
        let entry = self.intern(next)?;
        match ascii {
            Some(c) => {
                self.rows[usize::from(id)][c] = entry;
                let nothing = if self.restart {
                    self.later
                } else {
                    DEAD | NOTED
                };
                if id == self.later & !NOTED && entry == nothing {
                    self.begins[c] = 0;
                }
            }
            None => {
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
        if b < 128 {
            let entry = self.rows[usize::from(id)][usize::from(b)];
            if entry != UNKNOWN {
                return Some((entry, 1));
            }
            return Some((self.step(p, id, Unit::Scalar(char::from(b)))?, 1));
        }
        let unit = text[pos..].units().next()?;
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

/// Buffers for finding groups.
#[derive(Default)]
struct Walk {
    /// The ASCII characters that each instruction consumes.
    takes: Vec<u128>,
    visited: Vec<u64>,
    trail: Vec<(u32, u32)>,
    choices: Vec<(u32, u32, u32)>,
}

pub struct Scanner {
    any: Automaton,
    longest: Automaton,
    walk: Walk,
}

impl Scanner {
    /// None if the program asks for more than a set of states can tell.
    pub fn new(re: &Regex) -> Option<Self> {
        let p = &re.0;
        let plain = p.insts.iter().all(|inst| match inst {
            Inst::Assert(a) => matches!(
                a,
                Assert::LineStart | Assert::LineEnd | Assert::TextStart | Assert::TextEnd
            ),
            _ => true,
        });
        if !plain || p.backrefs || p.minimal != 0 || p.fragments || p.newline {
            return None;
        }
        Some(Self {
            any: Automaton::new(p, true),
            longest: Automaton::new(p, false),
            walk: Walk::default(),
        })
    }

    /// Whether RE, which this scanner was made for, matches in TEXT.
    #[inline]
    pub fn is_match(&mut self, re: &Regex, text: &[u8]) -> Option<bool> {
        self.search(re, text, 0)
    }
    fn search(&mut self, re: &Regex, text: &[u8], from: usize) -> Option<bool> {
        let a = &mut self.any;
        let mut entry = if from == 0 { a.first } else { a.later };
        let mut pos = from;
        loop {
            let id = entry & !NOTED;
            if entry & NOTED != 0 {
                let state = &a.states[usize::from(id)];
                if state.accept {
                    return Some(true);
                }
                if state.takers.is_empty() && !state.accept_end {
                    return Some(false);
                }
            }
            // Stay in the table while nothing is to be noted.
            let mut id = id;
            if id == a.later & !NOTED {
                pos = a.pass(text, pos);
            }
            while let Some(&b) = text.get(pos) {
                if b >= 128 {
                    break;
                }
                let next = a.rows[usize::from(id)][usize::from(b)];
                if next == UNKNOWN || next & NOTED != 0 {
                    break;
                }
                id = next;
                pos += 1;
            }
            if pos == text.len() {
                return Some(a.states[usize::from(id)].accept_end);
            }
            let (next, width) = a.next(&re.0, id, text, pos)?;
            entry = next;
            pos += width;
        }
    }

    /// The end of the longest match that starts at START, and how far the
    /// search went.
    #[inline]
    fn longest(&mut self, p: &Prog, text: &[u8], start: usize) -> Option<(Option<usize>, usize)> {
        let a = &mut self.longest;
        let mut entry = if start == 0 { a.first } else { a.later };
        let mut pos = start;
        let mut end = None;
        loop {
            let id = entry & !NOTED;
            if entry & NOTED != 0 {
                let state = &a.states[usize::from(id)];
                if state.accept {
                    end = Some(pos);
                }
                if state.takers.is_empty() && !state.accept_end {
                    return Some((end, pos));
                }
            }
            if pos == text.len() {
                if a.states[usize::from(id)].accept_end {
                    end = Some(pos);
                }
                return Some((end, pos));
            }
            let (next, width) = a.next(p, id, text, pos)?;
            entry = next;
            pos += width;
        }
    }

    /// The leftmost longest match at FROM or later. None if this takes too
    /// many attempts.
    pub fn find_at(
        &mut self,
        re: &Regex,
        text: &[u8],
        from: usize,
    ) -> Option<Option<Range<usize>>> {
        let p = &re.0;
        let mut pos = from;
        let mut work = 0;
        if from == 0 {
            if let (Some(end), _) = self.longest(p, text, 0)? {
                return Some(Some(0..end));
            }
            match text.units().next() {
                Some(c) => pos = c.width(),
                None => return Some(None),
            }
        }
        let later = self.longest.later;
        let id = later & !NOTED;
        let state = &self.longest.states[usize::from(id)];
        let (empty, at_end) = (state.accept, state.accept_end);
        if state.takers.is_empty() && !empty && !at_end {
            return Some(None);
        }
        loop {
            // Pass the characters that begin no match.
            loop {
                if !empty {
                    pos = self.longest.pass(text, pos);
                }
                if empty || pos == text.len() {
                    break;
                }
                let (next, width) = self.longest.next(p, id, text, pos)?;
                if next != DEAD | NOTED {
                    break;
                }
                pos += width;
            }
            if pos == text.len() {
                return Some((empty || at_end).then_some(pos..pos));
            }
            let (end, reached) = self.longest(p, text, pos)?;
            if let Some(end) = end {
                return Some(Some(pos..end));
            }
            work += reached - pos;
            if work > 4 * (text.len() - from) + 64 {
                return match self.search(re, text, pos)? {
                    true => None,
                    false => Some(None),
                };
            }
            pos += text[pos..].units().next().map_or(1, Unit::width);
        }
    }

    /// The groups of the match at SPAN. None if there is more than one way
    /// to match it, which takes a comparison.
    pub fn captures(&mut self, re: &Regex, text: &[u8], span: Range<usize>) -> Option<Captures> {
        let p = &re.0;
        let count = p.insts.len();
        let bits = (span.len() + 1) * count;
        if bits > 1 << 16 {
            return None;
        }
        let walk = &mut self.walk;
        if walk.takes.is_empty() {
            let mask = |&inst: &Inst| {
                (0..128u8)
                    .filter(|&b| p.takes(inst, Unit::Scalar(char::from(b))))
                    .fold(0u128, |mask, b| mask | 1 << b)
            };
            walk.takes = p.insts.iter().map(mask).collect();
        }
        walk.visited.clear();
        walk.visited.resize(bits / 64 + 1, 0);
        walk.trail.clear();
        walk.choices.clear();
        walk.choices.push((0, 0, 0));
        let mut found: Option<Vec<(u32, u32)>> = None;
        let mut again = Vec::new();
        while let Some((mut pc, mut at, depth)) = walk.choices.pop() {
            walk.trail.truncate(depth as usize);
            loop {
                let bit = at as usize * count + pc as usize;
                if walk.visited[bit / 64] >> (bit % 64) & 1 != 0 {
                    again.push((pc, at));
                    break;
                }
                walk.visited[bit / 64] |= 1 << (bit % 64);
                walk.trail.push((pc, at));
                let pos = span.start + at as usize;
                match p.insts[pc as usize] {
                    Inst::Match => {
                        if pos == span.end {
                            if found.is_some() {
                                return None;
                            }
                            found = Some(walk.trail.clone());
                        }
                        break;
                    }
                    Inst::Split(a, b) => {
                        walk.choices.push((b, at, walk.trail.len() as u32));
                        pc = a;
                    }
                    Inst::Jmp(a) => pc = a,
                    Inst::Clear(..) | Inst::Save(_) | Inst::Mark(_) => pc += 1,
                    Inst::Assert(a) => {
                        let cx = Context::at(text, pos, p.word_edges);
                        if !cx.holds(a, p.newline, (true, true)) {
                            break;
                        }
                        pc += 1;
                    }
                    inst => {
                        if pos == span.end {
                            break;
                        }
                        let b = text[pos];
                        if b < 128 {
                            if walk.takes[pc as usize] >> b & 1 == 0 {
                                break;
                            }
                            at += 1;
                        } else {
                            let unit = text[pos..].units().next()?;
                            if !p.takes(inst, unit) {
                                break;
                            }
                            at += unit.width() as u32;
                        }
                        pc += 1;
                    }
                }
            }
        }
        let path = found?;
        // Another way into a place on the path is another match.
        if again.iter().any(|place| path.contains(place)) {
            return None;
        }
        let mut caps = vec![None; p.nsub + 1];
        let mut starts = vec![0; p.nsub + 1];
        for (pc, at) in path {
            let pos = span.start + at as usize;
            match p.insts[pc as usize] {
                Inst::Clear(a, b) => caps[a as usize..b as usize].fill(None),
                Inst::Save(k) if k % 2 == 0 => starts[k as usize / 2] = pos,
                Inst::Save(k) => caps[k as usize / 2] = Some(starts[k as usize / 2]..pos),
                _ => {}
            }
        }
        Some(caps)
    }
}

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
        " +$",
        "(a?)(ab)?",
        "()a",
        "(a{2}|b){1,2}",
    ] {
        let re = Regex::new(pattern, Default::default()).unwrap();
        let mut scanner = Scanner::new(&re).unwrap();
        let mut x = 1u64;
        for _ in 0..400 {
            let mut text = Vec::new();
            x = x.wrapping_mul(6364136223846793005).wrapping_add(1);
            let mut bits = x >> 24;
            while bits > 1 {
                let piece = ["a", "b", "c", "é", " ", "a", "b", "\u{fc}"][bits as usize & 7];
                text.extend_from_slice(piece.as_bytes());
                bits >>= 5;
            }
            if x >> 63 == 1 {
                text.insert(text.len() / 2, 0xc3);
            }
            if let Some(hit) = scanner.is_match(&re, &text) {
                assert_eq!(
                    hit,
                    re.find_bytes(&text).unwrap().is_some(),
                    "{pattern} {text:?}"
                );
                settled[0] += 1;
            }
            let mut from = 0;
            loop {
                let expected = re.find_at_bytes(&text, from).unwrap();
                if let Some(found) = scanner.find_at(&re, &text, from) {
                    assert_eq!(found, expected, "{pattern} {text:?} {from}");
                    settled[1] += 1;
                }
                if let Some(span) = expected {
                    let expected = re.captures_at_bytes(&text, from).unwrap();
                    if let Some(caps) = scanner.captures(&re, &text, span) {
                        assert_eq!(Some(caps), expected, "{pattern} {text:?} {from}");
                        settled[2] += 1;
                    }
                }
                match text[from..].units().next() {
                    Some(c) => from += c.width(),
                    None => break,
                }
            }
        }
    }
    assert!(settled.iter().all(|&n| n > 5000), "{settled:?}");
    assert!(Scanner::new(&Regex::new(r"\<a", Default::default()).unwrap()).is_none());
    assert!(Scanner::new(&Regex::new(r"(a)\1", Default::default()).unwrap()).is_none());
}

#[test]
fn many_failed_attempts_end_the_search() {
    let re = Regex::new("a*b", Default::default()).unwrap();
    let mut scanner = Scanner::new(&re).unwrap();
    let text = vec![b'a'; 1 << 20];
    assert_eq!(scanner.find_at(&re, &text, 0), Some(None));
    let re = Regex::new(" +$", Default::default()).unwrap();
    let mut scanner = Scanner::new(&re).unwrap();
    let mut text = vec![b' '; 1 << 20];
    text.extend(b"x ");
    assert_eq!(scanner.find_at(&re, &text, 0), None);
}
