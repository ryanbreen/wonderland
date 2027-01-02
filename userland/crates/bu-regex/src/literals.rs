//! A search for any of many texts: the automaton of Aho and Corasick (1975), over
//! bytes. The states near its root, where a search spends its time, have a row
//! that names the next state for every byte. The others list what follows them.
use bu_bytes::{Charset, Unit};
use std::{
    collections::{HashSet, VecDeque},
    ops::Range,
};

/// The entries of all rows together. Each takes 4 bytes. Few of them put most states
/// of a test among the others.
const ENTRIES: usize = if cfg!(test) { 1 << 5 } else { 1 << 21 };
/// Set in an entry if a text ends where it leads.
const HIT: u32 = 1 << 31;
const NONE: u32 = u32::MAX;

#[derive(Clone, Copy)]
struct State {
    /// Where the longest text leads that ends here and starts later.
    fail: u32,
    /// The nearest state on that way in which a text ends, or none.
    output: u32,
    /// The characters on the way here, or the bytes where those are searched for. A
    /// part of a character counts as one.
    depth: u32,
    /// Its edges start here, and end where those of the next state start.
    edges: u32,
    literal: bool,
}

/// A state while texts are added.
#[derive(Default)]
struct Node {
    /// In the order of the bytes.
    edges: Vec<(u8, u32)>,
    depth: u32,
    literal: bool,
}

pub struct Set {
    fold: bool,
    word: fn(Unit) -> bool,
    cases: fn(char) -> Vec<char>,
    charset: Charset,
    nodes: Vec<Node>,
    /// Characters are compared, and a text has bytes that are none.
    broken: bool,
    /// In the order of their distance from the root.
    states: Vec<State>,
    edges: Vec<(u8, u32)>,
    /// The column of each byte. Those in no text share the first.
    columns: [u8; 256],
    /// The width of a row is a power of 2.
    shift: u32,
    rows: Vec<u32>,
    /// Few letters start a text, so that a search is mostly at the root.
    rare: bool,
    /// The texts themselves, where they are asked about as whole lines and nothing else.
    lines: Option<HashSet<Box<[u8]>>>,
}

impl Set {
    /// With FOLD, letters stand for all their cases. WORD says which characters are in words.
    pub fn new(fold: bool, charset: Charset, word: fn(Unit) -> bool) -> Self {
        Self::with_cases(fold, charset, word, |c| super::cases(c).collect())
    }

    /// The same, with the characters that CASES says are one letter.
    pub fn with_cases(
        fold: bool,
        charset: Charset,
        word: fn(Unit) -> bool,
        cases: fn(char) -> Vec<char>,
    ) -> Self {
        Self {
            fold,
            word,
            cases,
            charset,
            nodes: vec![Node::default()],
            broken: false,
            states: Vec::new(),
            edges: Vec::new(),
            columns: [0; 256],
            shift: 0,
            rows: Vec::new(),
            rare: false,
            lines: None,
        }
    }

    /// A set to ask whether a whole line is one of the texts, with no automaton. Only searches
    /// that are EXACT can ask it.
    pub fn of_lines(charset: Charset, word: fn(Unit) -> bool) -> Self {
        Self {
            lines: Some(HashSet::new()),
            ..Self::new(false, charset, word)
        }
    }

    /// Whether it was made of no text at all.
    pub fn is_empty(&self) -> bool {
        match &self.lines {
            Some(lines) => lines.is_empty(),
            None => self.states.len() == 1 && !self.states[0].literal,
        }
    }

    /// Characters are compared, and not bytes.
    fn by_character(&self) -> bool {
        self.fold && self.charset == Charset::Utf8
    }

    /// The node after AT for B. It is TO if there was none, or a new one.
    fn follow(&mut self, at: u32, b: u8, to: Option<u32>, depth: u32) -> u32 {
        let next = self.nodes.len() as u32;
        let edges = &mut self.nodes[at as usize].edges;
        match edges.binary_search_by_key(&b, |edge| edge.0) {
            Ok(i) => edges[i].1,
            Err(i) => {
                edges.insert(i, (b, to.unwrap_or(next)));
                if to.is_none() {
                    self.nodes.push(Node {
                        depth,
                        ..Node::default()
                    });
                }
                to.unwrap_or(next)
            }
        }
    }

    /// Add a text. The number is for `finish`.
    pub fn insert(&mut self, bytes: &[u8]) -> u32 {
        if let Some(lines) = &mut self.lines {
            lines.insert(bytes.into());
            return 0;
        }
        let mut at = 0;
        let mut depth = 0;
        if self.by_character() {
            for unit in Charset::Utf8.units(bytes) {
                depth += 1;
                let c = match unit {
                    Unit::Scalar(c) => c,
                    Unit::Invalid(b) => {
                        self.broken = true;
                        at = self.follow(at, b, None, depth);
                        continue;
                    }
                };
                // Every case of a letter leads to the same node.
                let mut end = None;
                for c in (self.cases)(c)
                    .into_iter()
                    .filter(|c| !c.is_ascii_uppercase())
                {
                    let mut buffer = [0; 4];
                    let (last, first) = c.encode_utf8(&mut buffer).as_bytes().split_last().unwrap();
                    let inside = first
                        .iter()
                        .fold(at, |at, &b| self.follow(at, b, None, depth));
                    end = Some(self.follow(inside, *last, end, depth));
                }
                at = end.unwrap_or(at);
            }
        } else {
            for &b in bytes {
                depth += 1;
                let b = if self.fold { b.to_ascii_lowercase() } else { b };
                at = self.follow(at, b, None, depth);
            }
        }
        let node = &mut self.nodes[at as usize];
        node.literal = true;
        // Bytes that are no character can be a part of one in another text.
        node.depth = depth;
        at
    }

    /// Make the automaton of the texts that were added. The result has the state in
    /// which each ends, by the number of that text.
    pub fn finish(&mut self) -> Vec<u32> {
        let nodes = std::mem::take(&mut self.nodes);
        let mut used = [false; 256];
        for &(b, _) in nodes.iter().flat_map(|node| &node.edges) {
            used[usize::from(b)] = true;
        }
        let mut count = 0;
        for (column, _) in self.columns.iter_mut().zip(used).filter(|(_, used)| *used) {
            count += 1;
            *column = count;
        }
        if self.fold {
            let (upper, lower) = self.columns.split_at_mut(usize::from(b'a'));
            upper[usize::from(b'A')..][..26].copy_from_slice(&lower[..26]);
        }
        self.shift = (usize::from(count) + 1).next_power_of_two().ilog2();
        // The number of each node as a state.
        let mut numbers = vec![NONE; nodes.len()];
        numbers[0] = 0;
        self.states.reserve(nodes.len());
        self.states.push(State {
            fail: 0,
            output: NONE,
            depth: 0,
            edges: 0,
            literal: nodes[0].literal,
        });
        let mut queue = VecDeque::from([0u32]);
        let mut number = 0;
        while let Some(at) = queue.pop_front() {
            let fail = self.states[number].fail;
            let start = self.edges.len();
            self.states[number].edges = start as u32;
            for &(b, next) in &nodes[at as usize].edges {
                let column = self.columns[usize::from(b)];
                let slot = &mut numbers[next as usize];
                if *slot == NONE {
                    *slot = self.states.len() as u32;
                    let node = &nodes[next as usize];
                    let fail = if number == 0 {
                        0
                    } else {
                        self.step(fail, column) & !HIT
                    };
                    let suffix = &self.states[fail as usize];
                    self.states.push(State {
                        fail,
                        output: if suffix.literal { fail } else { suffix.output },
                        depth: node.depth,
                        edges: 0,
                        literal: node.literal,
                    });
                    queue.push_back(next);
                }
                let state = &self.states[*slot as usize];
                let hit = state.literal || state.output != NONE;
                let entry = *slot | if hit { HIT } else { 0 };
                self.edges.push((column, entry));
            }
            let row = number << self.shift;
            if number == 0 {
                let start = if nodes[0].literal { HIT } else { 0 };
                self.rows = vec![start; 1 << self.shift];
            } else if row < ENTRIES && row == self.rows.len() {
                let from = (fail as usize) << self.shift;
                self.rows.extend_from_within(from..from + (1 << self.shift));
            }
            if row < self.rows.len() {
                for &(column, entry) in &self.edges[start..] {
                    self.rows[row + usize::from(column)] = entry;
                }
            }
            number += 1;
        }
        let common = b" etaoinsrhldcum".iter();
        let common = common.filter(|&&b| self.rows[usize::from(self.columns[usize::from(b)])] != 0);
        self.rare = common.count() < 3;
        numbers
    }

    fn edges(&self, state: u32) -> &[(u8, u32)] {
        let start = self.states[state as usize].edges as usize;
        let next = self.states.get(state as usize + 1);
        let end = next.map_or(self.edges.len(), |next| next.edges as usize);
        &self.edges[start..end]
    }

    /// The entry after STATE for a byte of COLUMN.
    fn step(&self, mut state: u32, column: u8) -> u32 {
        loop {
            let place = ((state as usize) << self.shift) + usize::from(column);
            if let Some(&entry) = self.rows.get(place) {
                return entry;
            }
            if let Some(edge) = self.edges(state).iter().find(|edge| edge.0 == column) {
                return edge.1;
            }
            state = self.states[state as usize].fail;
        }
    }

    /// Follow TEXT from POS on, up to the next place where a text ends. STATE is where
    /// that leaves the automaton.
    #[inline]
    fn run(&self, text: &[u8], pos: &mut usize, state: &mut u32) -> bool {
        let mut at = *state;
        'text: loop {
            if at == 0 && self.rare {
                *pos = self.pass(text, *pos);
            }
            while let Some(four) = text[*pos..].first_chunk::<4>() {
                let (mut next, mut plain) = (at, true);
                for &b in four {
                    let column = self.columns[usize::from(b)];
                    let place = ((next as usize) << self.shift) + usize::from(column);
                    let entry = self.rows.get(place).map_or(HIT, |&entry| entry);
                    plain &= entry & HIT == 0;
                    next = entry & !HIT;
                }
                if !plain {
                    break;
                }
                at = next;
                *pos += four.len();
                if at == 0 && self.rare {
                    continue 'text;
                }
            }
            // One of the next four needs a closer look.
            for _ in 0..4 {
                let Some(&b) = text.get(*pos) else {
                    *state = at;
                    return false;
                };
                let entry = self.step(at, self.columns[usize::from(b)]);
                *pos += 1;
                at = entry & !HIT;
                if entry & HIT != 0 {
                    *state = at;
                    return true;
                }
            }
        }
    }

    /// The next place where a text may start.
    fn pass(&self, text: &[u8], mut pos: usize) -> usize {
        let begins = |b: u8| self.rows[usize::from(self.columns[usize::from(b)])];
        while let Some(block) = text[pos..].first_chunk::<8>() {
            if block.iter().fold(0, |any, &b| any | begins(b)) != 0 {
                break;
            }
            pos += block.len();
        }
        pos
    }

    /// Where a text of DEPTH that ends at END starts.
    fn start(&self, text: &[u8], end: usize, depth: usize) -> usize {
        let start = end - depth.min(end);
        if !self.by_character() || text[start..end].is_ascii() {
            return start;
        }
        let units = self.charset.units(&text[..end]).rev().take(depth);
        end - units.map(|unit| unit.width()).sum::<usize>()
    }

    /// Ask about each place in BLOCK where one of the texts is, which must not be empty,
    /// up to the first yes. TEST has where it starts, and the state in which it ends.
    pub fn visit<E>(
        &self,
        block: &[u8],
        from: usize,
        mut test: impl FnMut(usize, u32) -> Result<bool, E>,
    ) -> Result<bool, E> {
        let (mut pos, mut state) = (from, 0);
        while self.run(block, &mut pos, &mut state) {
            let mut next = state;
            while next != NONE {
                let State {
                    output,
                    depth,
                    literal,
                    ..
                } = self.states[next as usize];
                if literal {
                    let start = self.start(block, pos, depth as usize);
                    if self.whole(block, start..pos, depth) && test(start, next)? {
                        return Ok(true);
                    }
                }
                next = output;
            }
        }
        Ok(false)
    }

    /// Whether SPAN, where a text of DEPTH was found, starts where a character does.
    fn whole(&self, text: &[u8], span: Range<usize>, depth: u32) -> bool {
        if self.broken {
            // The last of its bytes can be a part of a character here.
            self.charset.is_boundary(text, span.start) && self.is(&text[span])
        } else {
            depth > 0 || self.charset.is_boundary(text, span.start)
        }
    }

    /// The longest text that ends in STATE at END and stands where it may, with the
    /// place where it starts.
    fn ending(&self, text: &[u8], end: usize, state: u32, word: bool) -> Option<(usize, u32)> {
        if word
            && self
                .charset
                .units(&text[end..])
                .next()
                .is_some_and(self.word)
        {
            return None;
        }
        let mut next = state;
        while next != NONE {
            let state = &self.states[next as usize];
            next = state.output;
            if !state.literal {
                continue;
            }
            let start = self.start(text, end, state.depth as usize);
            let whole = self.whole(text, start..end, state.depth);
            if whole
                && !(word
                    && self
                        .charset
                        .units(&text[..start])
                        .next_back()
                        .is_some_and(self.word))
            {
                return Some((start, state.depth));
            }
        }
        None
    }

    /// Whether TEXT is one of the texts.
    fn is(&self, text: &[u8]) -> bool {
        if let Some(lines) = &self.lines {
            return lines.contains(text);
        }
        let mut at = 0;
        for &b in text {
            let column = self.columns[usize::from(b)];
            let entry = if at == 0 {
                Some(self.rows[usize::from(column)]).filter(|&entry| entry & !HIT != 0)
            } else {
                let mut edges = self.edges(at).iter();
                edges.find(|edge| edge.0 == column).map(|edge| edge.1)
            };
            match entry {
                Some(entry) => at = entry & !HIT,
                None => return false,
            }
        }
        self.states[at as usize].literal
    }

    /// The first and then longest text in BYTES at FROM or later, as a WORD, or as all
    /// there is if EXACT.
    pub fn find(
        &self,
        bytes: &[u8],
        mut from: usize,
        word: bool,
        exact: bool,
    ) -> Option<Range<usize>> {
        while self.fold && !self.charset.is_boundary(bytes, from) {
            from += 1;
        }
        if self.is_empty() {
            return None;
        }
        if exact {
            return (from == 0 && self.is(bytes)).then_some(0..bytes.len());
        }
        let mut state = 0;
        let mut pos = from;
        let mut best = None;
        // The characters from the start of the best one up to here.
        let mut length = 0;
        let mut hit = self.states[0].literal;
        loop {
            if hit {
                let found = self.ending(bytes, pos, state, word);
                let earlier = |best: &Range<usize>| found.is_some_and(|f| f.0 <= best.start);
                if let Some((start, depth)) = found.filter(|_| best.as_ref().is_none_or(earlier)) {
                    best = Some(start..pos);
                    length = depth;
                }
            }
            if best.is_none() {
                hit = self.run(bytes, &mut pos, &mut state);
                if !hit {
                    return None;
                }
                continue;
            }
            // A longer one can only be on the way that starts there or before.
            if pos == bytes.len() || self.states[state as usize].depth < length {
                return best;
            }
            let b = bytes[pos];
            let entry = self.step(state, self.columns[usize::from(b)]);
            length += u32::from(!self.by_character() || b & 0xc0 != 0x80);
            pos += 1;
            state = entry & !HIT;
            hit = entry & HIT != 0;
        }
    }

    /// The first line of BLOCK with one of the texts, without its LF. FROM is where a
    /// line starts, and every line ends at LF.
    pub fn line(&self, block: &[u8], from: usize, word: bool, exact: bool) -> Option<Range<usize>> {
        let end = |pos: usize| pos + super::find_byte(&block[pos..], b'\n').unwrap_or(0);
        // An empty text is in many lines, and in all without WORD.
        if exact || self.states[0].literal {
            let mut start = from;
            while start < block.len() {
                let line = start..end(start);
                if self.find(&block[line.clone()], 0, word, exact).is_some() {
                    return Some(line);
                }
                start = line.end + 1;
            }
            return None;
        }
        let (mut pos, mut state) = (from, 0);
        while self.run(block, &mut pos, &mut state) {
            if !word && !self.broken || self.ending(block, pos, state, word).is_some() {
                let start = block[from..pos].iter().rposition(|&b| b == b'\n');
                return Some(start.map_or(from, |i| from + i + 1)..end(pos));
            }
        }
        None
    }
}

#[test]
fn a_search_for_many_texts_agrees_with_one_for_each() {
    fn inside(unit: Unit) -> bool {
        unit.scalar().is_some_and(crate::word)
    }
    let pieces = [
        "a", "b", "A", "s", "ſ", "é", "É", "_", " ", "-", "ɐ", "Ɐ", "x", "y", "z", "w",
    ];
    let mut x = 1u64;
    let mut take = |from: &[&str]| {
        x = x.wrapping_mul(6364136223846793005).wrapping_add(1);
        from[(x >> 33) as usize % from.len()].to_owned()
    };
    for round in 0..2000 {
        let few: Vec<&str> = pieces[round % 5..][..2 + round % 11].to_vec();
        let (fold, word) = (round % 2 == 0, round % 3 == 0);
        let charset = [Charset::Utf8, Charset::Bytes][round / 2 % 2];
        let texts: Vec<String> = (0..1 + round % 20)
            .map(|i| (0..1 + i % 4).map(|_| take(&few)).collect())
            .collect();
        let mut set = Set::new(fold, charset, inside);
        for text in &texts {
            set.insert(text.as_bytes());
        }
        set.finish();
        let same = |a: &[u8], b: &[u8]| {
            let folds = |a: Unit, b: Unit| a.equal(b, |a, b| super::fold(a) == super::fold(b));
            let (mut a, mut b) = (charset.units(a), charset.units(b));
            loop {
                match (a.next(), b.next()) {
                    (None, None) => return true,
                    (Some(a), Some(b)) if a == b || fold && folds(a, b) => {}
                    _ => return false,
                }
            }
        };
        let block: String = (0..6)
            .map(|_| (0..round % 30).map(|_| take(&few)).collect::<String>() + "\n")
            .collect();
        let mut first = None;
        let mut start = 0;
        for line in block.split_inclusive('\n') {
            let line = line.trim_end_matches('\n').as_bytes();
            // The longest of those that start first.
            let expected = (0..line.len()).find_map(|from| {
                let ends = (from + 1..=line.len()).rev();
                let mut spans = ends.map(|end| from..end);
                spans.find(|span| {
                    let edges = !charset
                        .units(&line[..span.start])
                        .next_back()
                        .is_some_and(inside)
                        && !charset.units(&line[span.end..]).next().is_some_and(inside);
                    let whole = fold || charset == Charset::Bytes;
                    let whole = !whole || charset.is_boundary(line, span.start);
                    whole
                        && (!word || edges)
                        && texts
                            .iter()
                            .any(|t| same(t.as_bytes(), &line[span.clone()]))
                })
            });
            assert_eq!(
                set.find(line, 0, word, false),
                expected,
                "{texts:?} {line:?} {fold} {word}"
            );
            let whole = texts.iter().any(|t| same(t.as_bytes(), line));
            assert_eq!(set.find(line, 0, false, true).is_some(), whole);
            if expected.is_some() && first.is_none() {
                first = Some(start..start + line.len());
            }
            start += line.len() + 1;
        }
        assert_eq!(
            set.line(block.as_bytes(), 0, word, false),
            first,
            "{texts:?} {block:?}"
        );
    }
}
