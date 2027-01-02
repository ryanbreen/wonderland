//! Rules of one's own for the colors of a text: what `:syntax keyword`, `match`, and `region`
//! define, and what they make of a line. Vim's reference manual, syntax.txt, from :syn-define
//! on. What it leaves open is measured with rules that were written for that.
//!
//! What is open where a line starts is a stack of items, which gets a number, so that an edit
//! has only the lines after it read again until that number is the same as before.
use super::{is_blank, Span};
use crate::{
    buffer::Buffer,
    classes,
    pattern::{Found, Pattern},
};
use bu_bytes::ByteSlice;
use std::{
    cell::RefCell,
    collections::HashMap,
    rc::Rc,
    sync::atomic::{AtomicU64, Ordering},
};

/// A group, by its number in the table of all, or a cluster, by its number in the rules.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Wanted {
    Group(usize),
    Cluster(usize),
}
/// The groups that an item takes in, or that can come after it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Groups {
    AllBut(Vec<Wanted>),
    /// All items that are not `contained`, but for some.
    Top(Vec<Wanted>),
    /// All items that are, but for some.
    Contained(Vec<Wanted>),
    These(Vec<Wanted>),
}

/// What all kinds of items have.
#[derive(Clone, Debug, Default)]
pub(crate) struct Traits {
    pub group: usize,
    /// The number of the :syntax include that it came with.
    pub tag: usize,
    pub contained: bool,
    /// The same without what :syntax include says of all that it reads.
    pub inner: bool,
    pub transparent: bool,
    pub conceal: bool,
    pub sign: Option<char>,
    pub skipwhite: bool,
    pub skipnl: bool,
    pub skipempty: bool,
    pub next: Option<Groups>,
    pub within: Option<Groups>,
    /// The kinds of words in code that it can be in, for the colors that are a part of vi.
    pub kinds: [u64; 4],
}
#[derive(Clone, Debug)]
pub(crate) struct Word {
    pub traits: Traits,
    pub text: Vec<u8>,
}

/// The offsets after a pattern, in the order of NAMES: from the end of the match or from its
/// start, and how many characters.
pub(crate) const NAMES: [&str; 7] = ["ms", "me", "hs", "he", "rs", "re", "lc"];
pub(crate) type Offsets = [Option<(bool, i64)>; 7];
const MS: usize = 0;
const ME: usize = 1;
const HS: usize = 2;
const HE: usize = 3;
const RS: usize = 4;
const RE: usize = 5;
const LC: usize = 6;

pub(crate) struct Piece {
    /// The pattern with the characters around it.
    pub text: Vec<u8>,
    pub re: Pattern,
    pub offsets: Offsets,
    pub group: Option<usize>,
    /// It takes the end of a line, and what it is in goes on in the next one.
    pub eol: bool,
}
#[derive(Default)]
pub(crate) struct Item {
    pub traits: Traits,
    pub region: bool,
    pub contains: Option<Groups>,
    pub starts: Vec<Piece>,
    pub skip: Option<Piece>,
    pub ends: Vec<Piece>,
    pub oneline: bool,
    pub fold: bool,
    pub display: bool,
    pub extend: bool,
    pub keepend: bool,
    pub concealends: bool,
    pub excludenl: bool,
}
#[derive(Clone)]
pub(crate) struct Cluster {
    pub name: String,
    pub list: Vec<Wanted>,
}
/// How to find out what is open at a place far down. The text is read from its start here, or
/// from some lines above.
#[derive(Clone, Default)]
pub(crate) struct Sync {
    pub comment: bool,
    pub least: usize,
    pub most: usize,
    pub breaks: usize,
    pub goes_on: Option<Vec<u8>>,
    /// The groups with sync patterns, and how each is shown.
    pub items: Vec<(usize, Vec<u8>)>,
}
pub(crate) const ALL: usize = usize::MAX;

#[derive(Clone, Default)]
pub(crate) struct Rules {
    pub items: Vec<Rc<Item>>,
    pub words: Vec<Word>,
    /// The words by their texts: with their case, and without it.
    tables: [HashMap<Vec<u8>, Vec<usize>>; 2],
    pub clusters: Vec<Rc<Cluster>>,
    /// What :syntax case, conceal, foldlevel, spell, and iskeyword said last.
    pub icase: bool,
    pub conceal: bool,
    pub minimum: bool,
    pub spell: u8,
    pub iskeyword: Option<Vec<u8>>,
    pub sync: Sync,
    /// The colors that are a part of vi do not show, because the user has files of his own for
    /// the language.
    pub alone: bool,
    /// The include that is read now, how many there were, and the cluster for its items.
    pub tag: usize,
    pub tags: usize,
    pub list: Option<usize>,
    /// Which items can start in an item: the owner of the list of what it contains, and the
    /// item itself.
    allowed: RefCell<HashMap<(usize, usize, bool), Rc<[usize]>>>,
    /// Another number after each change.
    pub version: u64,
}

/// How long a word of a rule can be: Vim's reference manual, :syn-keyword.
const LONGEST: usize = 80;
/// How deep items can be in each other.
const DEEPEST: usize = 200;
/// How many steps the patterns can take in one line, and one search of them.
const MOST_STEPS: usize = 3_000_000;
const ONE_SEARCH: usize = 400_000;
/// Nothing, as the number of an item.
const NONE: usize = usize::MAX;

static VERSION: AtomicU64 = AtomicU64::new(1);

impl Rules {
    pub fn is_empty(&self) -> bool {
        self.items.is_empty() && self.words.is_empty()
    }
    /// Something changed.
    pub fn changed(&mut self) {
        self.version = VERSION.fetch_add(1, Ordering::Relaxed);
        self.allowed.get_mut().clear();
    }
    pub fn add_word(&mut self, word: Word) {
        let icase = self.icase;
        let key = match icase {
            true => lower(&word.text),
            false => word.text.clone(),
        };
        let table = &mut self.tables[usize::from(icase)];
        table.entry(key).or_default().push(self.words.len());
        self.words.push(word);
    }
    /// Forget the items of a group, or all.
    pub fn forget(&mut self, group: Option<usize>) {
        let goes = |traits: &Traits| group.is_none_or(|group| traits.group == group);
        self.items.retain(|item| !goes(&item.traits));
        let mut numbers = Vec::new();
        let mut left = 0;
        for word in &self.words {
            let stays = !goes(&word.traits);
            numbers.push(stays.then_some(left));
            left += usize::from(stays);
        }
        for table in &mut self.tables {
            table.retain(|_, list| {
                *list = list.iter().filter_map(|at| numbers[*at]).collect();
                !list.is_empty()
            });
        }
        self.words.retain(|word| !goes(&word.traits));
        self.changed();
    }

    fn has(&self, list: &[Wanted], group: usize, deep: usize) -> bool {
        list.iter().any(|wanted| match *wanted {
            Wanted::Group(own) => own == group,
            Wanted::Cluster(at) => {
                deep < 30
                    && self
                        .clusters
                        .get(at)
                        .is_some_and(|cluster| self.has(&cluster.list, group, deep + 1))
            }
        })
    }
    /// The number of a cluster that stands for a part of the text with words to check, or
    /// without them.
    fn mark(&self, name: &str) -> Option<usize> {
        let same = |cluster: &Rc<Cluster>| cluster.name.eq_ignore_ascii_case(name);
        self.clusters.iter().position(same)
    }
    fn leads_to(&self, list: &[Wanted], mark: usize, deep: usize) -> bool {
        list.iter().any(|wanted| match *wanted {
            Wanted::Cluster(at) if at == mark => true,
            Wanted::Cluster(at) if deep < 30 => {
                let cluster = self.clusters.get(at);
                cluster.is_some_and(|cluster| self.leads_to(&cluster.list, mark, deep + 1))
            }
            _ => false,
        })
    }
    /// Whether the spelling of the text in an item is looked at, by what it contains, or that of
    /// a word: Vim's reference manual, spell-syntax and :syn-spell.
    fn spells(&self, contains: Option<&Groups>) -> bool {
        let (spell, not) = (self.mark("Spell"), self.mark("NoSpell"));
        if (spell, not) == (None, None) {
            return self.spell != 2;
        }
        let Some(contains) = contains else {
            return spell.is_none();
        };
        let these = match contains {
            Groups::These(list) => Some(list),
            _ => None,
        };
        if not.is_some_and(|not| these.is_some_and(|list| self.leads_to(list, not, 0))) {
            return false;
        }
        spell.is_none_or(|spell| match contains {
            Groups::These(list) => self.leads_to(list, spell, 0),
            Groups::AllBut(list) | Groups::Top(list) | Groups::Contained(list) => {
                !self.leads_to(list, spell, 0)
            }
        })
    }
    /// The same for the text that is in no item.
    pub fn spells_outside(&self) -> bool {
        match self.spell {
            0 => self.mark("Spell").is_none(),
            state => state == 1,
        }
    }
    /// Whether some groups have an item among them.
    fn holds(&self, groups: &Groups, tag: usize, own: &Traits) -> bool {
        let but = |list: &[Wanted]| own.tag == tag && !self.has(list, own.group, 0);
        match groups {
            Groups::AllBut(list) => but(list),
            Groups::Top(list) => !own.inner && but(list),
            Groups::Contained(list) => own.inner && but(list),
            Groups::These(list) => self.has(list, own.group, 0),
        }
    }
    /// Whether an item can start in another one, `top`, that takes in what `owner` says.
    fn can_start(&self, own: &Traits, owner: usize, top: usize) -> bool {
        if let (Some(within), Some(top)) = (&own.within, self.items.get(top)) {
            if self.holds(within, own.tag, &top.traits) {
                return true;
            }
        }
        match self.items.get(owner) {
            // It is transparent, and lies on nothing.
            None => !own.contained,
            Some(owner) => {
                let contains = owner.contains.as_ref();
                contains.is_some_and(|contains| self.holds(contains, owner.traits.tag, own))
            }
        }
    }
    /// The items that can start there.
    fn allowed(&self, owner: usize, top: usize, shines: bool) -> Rc<[usize]> {
        if let Some(known) = self.allowed.borrow().get(&(owner, top, shines)) {
            return known.clone();
        }
        let bare = (owner, top) == (NONE, NONE);
        let found: Rc<[usize]> = (0..self.items.len())
            .filter(|&at| {
                let own = &self.items[at].traits;
                self.can_start(own, owner, top)
                    // Such an item can start in what is colored without rules.
                    || bare && shines && own.kinds != [0; 4]
            })
            .collect();
        let mut allowed = self.allowed.borrow_mut();
        allowed.insert((owner, top, shines), found.clone());
        found
    }
    /// How many lines above a change have to be read again.
    pub fn back(&self) -> usize {
        let pieces = self.items.iter().flat_map(|item| {
            let ends = item.ends.iter().chain(&item.skip);
            item.starts.iter().chain(ends)
        });
        let lines = pieces
            .filter(|piece| piece.re.takes_lines())
            .map(|piece| {
                piece
                    .text
                    .windows(2)
                    .filter(|w| w == b"\\n" || w == b"\\_")
                    .count()
            })
            .max();
        lines.unwrap_or(0).max(self.sync.breaks).min(50)
    }
}

fn lower(text: &[u8]) -> Vec<u8> {
    match std::str::from_utf8(text) {
        Ok(text) => text.to_lowercase().into_bytes(),
        Err(_) => text.to_ascii_lowercase(),
    }
}

/// A place: how many lines below this one, and the byte.
type Point = (usize, usize);

/// Where an item ends.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct End {
    /// Where the match of the pattern starts.
    from: Point,
    stop: Point,
    /// Where its color ends.
    shown: Point,
    /// Where the color of the end starts, and which that is.
    tail: Option<(Point, usize)>,
    eol: bool,
    /// It is the end of the item around it.
    cut: bool,
}
/// An item that is open.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Live {
    item: usize,
    /// Which of its patterns it starts with.
    piece: usize,
    /// Where it starts in this line.
    began: Option<usize>,
    /// Where its color starts.
    shown: Point,
    /// Up to where its start has a color of its own, and which.
    head: Option<(Point, usize)>,
    /// The end is not before this.
    body: Point,
    end: Option<End>,
    outer: Rc<Vec<Vec<u8>>>,
    /// Which one it is of all that start in its line, and the same for its start and its end
    /// where they have a color of their own.
    number: u32,
    head_number: u32,
    tail_number: u32,
    /// Its text can be concealed.
    hides: bool,
}
/// What is seen in a part of a line.
#[derive(Default)]
struct Face {
    group: Option<usize>,
    /// What conceals the text, by its number, and the character for it.
    hide: Option<(u32, u32)>,
    end: usize,
}
/// What can come next: the items that the last one names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Next {
    Item(usize),
    Word(usize),
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct State {
    live: Vec<Live>,
    next: Option<Next>,
}
/// The states that lines start in, by their numbers. 0 is that nothing is open.
#[derive(Default)]
pub(crate) struct States {
    all: Vec<State>,
    numbers: HashMap<State, u32>,
}
/// The number of a line's state that is lost, as there are too many.
const MOST_STATES: usize = 200_000;
impl States {
    pub fn clear(&mut self) {
        self.all.clear();
        self.numbers.clear();
    }
    pub fn number(&mut self, state: State) -> u32 {
        if state == State::default() || self.all.len() >= MOST_STATES {
            return 0;
        }
        if let Some(&number) = self.numbers.get(&state) {
            return number;
        }
        self.all.push(state.clone());
        let number = self.all.len() as u32;
        self.numbers.insert(state, number);
        number
    }
    pub fn state(&self, number: u32) -> State {
        let at = (number as usize).checked_sub(1);
        at.and_then(|at| self.all.get(at))
            .cloned()
            .unwrap_or_default()
    }
}

/// A match of a pattern that starts an item.
#[derive(Clone)]
struct Hit {
    /// Where the item starts.
    at: usize,
    /// Where the pattern starts, with what comes before \zs.
    began: usize,
    piece: usize,
    from: Point,
    to: Point,
    outer: Rc<Vec<Vec<u8>>>,
}
/// A place in a line where somebody wants to know what is open.
#[derive(Default)]
pub(crate) struct Probe {
    pub at: usize,
    /// The groups, the outermost one first.
    pub stack: Vec<usize>,
    /// The one that is seen there, where what is transparent has a group too.
    pub group: Option<usize>,
}
/// How many items with folds are open: at the start of a line, at most, and at its end.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Folds {
    pub start: usize,
    pub least: usize,
    pub end: usize,
    /// The number of what is open at the start.
    pub state: u32,
}

pub(crate) struct Scan<'a> {
    rules: &'a Rules,
    text: &'a Buffer,
    /// The line, from 1.
    row: usize,
    line: &'a [u8],
    /// What the words of the line are without rules.
    base: &'a [Span],
    live: Vec<Live>,
    next: Option<Next>,
    /// The colors that are a part of vi show where no rule matches.
    shines: bool,
    /// The number of the first pattern of each item.
    firsts: Vec<usize>,
    /// The patterns that started and ended at a byte, with nothing between.
    done: (usize, Vec<(usize, usize)>),
    /// The next match of each pattern that starts an item: from where it was looked for, and what there was.
    hits: Vec<Option<(usize, Option<Hit>)>>,
    out: Vec<Span>,
    /// Whether somebody wants the parts of the line.
    pub wants: bool,
    pub probe: Option<Probe>,
    /// Where a match had nothing in it. Measured: nothing else starts there, unless other
    /// items can come next.
    stuck: Option<usize>,
    pub folds: Folds,
    steps: usize,
    numbers: u32,
}

impl<'a> Scan<'a> {
    pub fn new(
        rules: &'a Rules,
        text: &'a Buffer,
        row: usize,
        line: &'a [u8],
        base: &'a [Span],
        shines: bool,
    ) -> Self {
        let mut count = 0;
        let firsts = rules.items.iter().map(|item| {
            count += item.starts.len();
            count - item.starts.len()
        });
        let firsts = firsts.collect();
        Self {
            rules,
            text,
            row,
            line,
            base,
            live: Vec::new(),
            next: None,
            firsts,
            done: (0, Vec::new()),
            hits: vec![None; count],
            out: Vec::new(),
            shines,
            wants: false,
            probe: None,
            stuck: None,
            folds: Folds::default(),
            steps: MOST_STEPS,
            numbers: 0,
        }
    }
    fn item(&self, at: usize) -> &'a Item {
        &self.rules.items[at]
    }

    /// Find a pattern from a byte on. A pattern that takes too long matches nothing.
    fn find(&mut self, piece: &Piece, from: usize) -> Option<Found> {
        if self.steps == 0 || from > self.line.len() {
            return None;
        }
        let most = self.steps.min(ONE_SEARCH);
        piece.re.limit(most);
        // Vim's reference manual, :syn-lc: the match can start that far back.
        let back = piece.offsets[LC].map_or(0, |(_, n)| usize::try_from(n).unwrap_or(0));
        let start = step(self.line, from, -(back as i64));
        let found = piece.re.find(self.text, self.row, start);
        self.steps -= (most - piece.re.left()).min(self.steps);
        found.ok().flatten()
    }
    /// The start and the end of a match, from this line on.
    fn span(&self, found: &Found) -> (Point, Point) {
        let (from, to) = (found.from(), found.to());
        let row = |row: usize| row.saturating_sub(self.row);
        ((row(from.row), from.col), (row(to.row), to.col))
    }
    /// Where an offset is, or what is usual without one.
    fn offset(&self, piece: &Piece, which: usize, from: Point, to: Point, usual: Point) -> Point {
        let Some((end, count)) = piece.offsets[which] else {
            return usual;
        };
        let (row, col) = if end { to } else { from };
        // Measured: "e" is the last character where something starts.
        let count = count - i64::from(end && matches!(which, MS | HS));
        let line = match row {
            0 => self.line,
            _ => self.text.line(self.row + row).unwrap_or_default(),
        };
        (row, step(line, col, count))
    }

    /// The same at the end of a region. Measured: "s" is after the first character there.
    fn end_offset(
        &self,
        piece: &Piece,
        which: usize,
        from: Point,
        to: Point,
        usual: Point,
    ) -> Point {
        let place = self.offset(piece, which, from, to, usual);
        match piece.offsets[which] {
            Some((false, _)) => (place.0, step(self.line, place.1, 1)),
            _ => place,
        }
    }

    /// The first match of an item at a byte or after it.
    fn hit(&mut self, (at, piece): (usize, usize), col: usize) -> Option<Hit> {
        let number = self.firsts[at] + piece;
        if let Some((from, hit)) = &self.hits[number] {
            // Measured: what comes before \zs is looked for from the byte on too.
            if *from <= col && hit.as_ref().is_none_or(|hit| hit.at.min(hit.began) >= col) {
                return hit.clone();
            }
        }
        let hit = self.look_for((at, piece), col);
        // An offset can put the start of a later match further on.
        let sure = hit.is_some() || self.item(at).starts[piece].offsets[MS].is_none();
        self.hits[number] = sure.then(|| (col, hit.clone()));
        hit
    }
    fn look_for(&mut self, (at, n): (usize, usize), col: usize) -> Option<Hit> {
        let item = self.item(at);
        let piece = &item.starts[n];
        let len = self.line.len();
        let mut from = col;
        loop {
            let found = self.find(piece, from)?;
            let (start, end) = self.span(&found);
            let usual = match piece.offsets[LC] {
                Some((_, count)) => (start.0, step(self.line, start.1, count)),
                None => start,
            };
            let place = self.offset(piece, MS, start, end, usual);
            // Measured: nothing starts after the last character of a line, but in an empty one.
            if place.0 > 0 || place.1 >= len.max(1) {
                return None;
            }
            // Measured: a region with "nextgroup" does not start where its start has nothing in it.
            let void = match item.region {
                true => item.traits.next.is_some() && place == end,
                false => self.offset(piece, ME, start, end, end) < place && start < end,
            };
            let void = void || start == end && piece.offsets[LC].is_some();
            if place.1 >= col && !void {
                let outer = match piece.re.has_outer() {
                    true => Rc::new(piece.re.outer()),
                    false => Rc::default(),
                };
                let hit = Hit {
                    at: place.1,
                    began: found.began.col,
                    piece: n,
                    from: start,
                    to: end,
                    outer,
                };
                if !item.region || !item.oneline {
                    return Some(hit);
                }
                let live = self.live_of(at, &hit);
                if live.body.0 == 0 && self.end_of(&live, live.body.1).is_some() {
                    return Some(hit);
                }
            }
            if place.1 < col && piece.offsets[MS].is_some() {
                return None;
            }
            from = self.after(from.max(start.1));
            if from > len {
                return None;
            }
        }
    }
    /// Whether a pattern already started something at a byte: Vim's reference manual,
    /// :syn-transparent: an item is not in itself at the same place.
    fn again(&self, own: (usize, usize), col: usize) -> bool {
        let live = |live: &Live| (live.item, live.piece) == own && live.began == Some(col);
        self.live.iter().any(live) || self.done.0 == col && self.done.1.contains(&own)
    }
    /// The byte after the character at one.
    fn after(&self, col: usize) -> usize {
        let rest = self.line.get(col..).unwrap_or_default();
        col + rest.units().next().map_or(1, |unit| unit.width())
    }

    /// What is open after an item started.
    fn live_of(&self, at: usize, hit: &Hit) -> Live {
        let item = self.item(at);
        let piece = &item.starts[hit.piece];
        let (from, to) = (hit.from, hit.to);
        let least = (0, hit.at);
        let shown = self.offset(piece, HS, from, to, from).max(least);
        let mut live = Live {
            item: at,
            piece: hit.piece,
            began: Some(hit.at),
            shown,
            head: None,
            body: to.max((0, hit.at)),
            end: None,
            outer: hit.outer.clone(),
            number: 0,
            head_number: 0,
            tail_number: 0,
            hides: false,
        };
        if item.region {
            if let Some(group) = piece.group {
                let end = self.offset(piece, RS, from, to, to).max(least);
                live.head = Some((end, group));
                live.body = end;
            }
            return live;
        }
        let stop = self.offset(piece, ME, from, to, to).max(least);
        live.end = Some(End {
            from: stop,
            stop,
            shown: self.offset(piece, HE, from, to, to).min(stop),
            tail: None,
            eol: piece.eol,
            cut: false,
        });
        live
    }

    /// Where a region ends, if that is in this line, from a byte on.
    fn end_of(&mut self, live: &Live, col: usize) -> Option<End> {
        let item = self.item(live.item);
        let mut col = col;
        loop {
            let mut best: Option<(Point, Point, usize)> = None;
            for (n, piece) in item.ends.iter().enumerate() {
                piece.re.give_outer(&live.outer);
                let Some(found) = self.find(piece, col) else {
                    continue;
                };
                let (mut from, to) = self.span(&found);
                if let Some((_, count)) = piece.offsets[LC] {
                    from.1 = step(self.line, from.1, count);
                }
                if from.0 == 0 && best.is_none_or(|best| from <= best.0) {
                    best = Some((from, to, n));
                }
            }
            let (from, to, n) = best?;
            if let Some(piece) = &item.skip {
                piece.re.give_outer(&live.outer);
                if let Some(found) = self.find(piece, col) {
                    let (start, end) = self.span(&found);
                    if start <= from {
                        let end = self.offset(piece, ME, start, end, end);
                        if end.0 > 0 {
                            return None;
                        }
                        col = if end.1 > col { end.1 } else { self.after(col) };
                        if col >= self.line.len() {
                            return None;
                        }
                        continue;
                    }
                }
            }
            let piece = &item.ends[n];
            let least = (0, col);
            let mut stop = self.end_offset(piece, ME, from, to, to).max(least);
            let shown = self.end_offset(piece, HE, from, to, to).min(stop);
            if piece.group.is_some() {
                stop = shown.max(least);
            }
            return Some(End {
                from,
                stop,
                shown,
                tail: piece
                    .group
                    // Measured: one with the group of the region is a part of it.
                    .filter(|group| *group != item.traits.group)
                    .map(|group| (self.offset(piece, RE, from, to, from), group)),
                eol: piece.eol,
                cut: false,
            });
        }
    }
    /// Find the end of an open region again.
    fn close(&mut self, at: usize, col: usize) {
        let live = self.live[at].clone();
        if !self.item(live.item).region {
            return;
        }
        let end = match live.body {
            (0, body) => self.end_of(&live, col.max(body)),
            _ => None,
        };
        self.live[at].end = end;
    }
    /// Let the ends of items with keepend hold for what is in them: Vim's reference manual,
    /// :syn-keepend and :syn-extend.
    fn cut(&mut self) {
        let mut cap: Option<Point> = None;
        for at in 0..self.live.len() {
            let item = self.item(self.live[at].item);
            if item.extend {
                cap = None;
            }
            if let Some(cap) = cap {
                let live = &mut self.live[at];
                if live.end.as_ref().is_none_or(|end| end.stop > cap) {
                    let old = live.end.take();
                    live.end = Some(End {
                        from: cap,
                        stop: cap,
                        shown: old.as_ref().map_or(cap, |end| end.shown.min(cap)),
                        tail: old.and_then(|end| end.tail),
                        eol: false,
                        cut: true,
                    });
                }
            }
            if item.keepend {
                // Measured: nothing in it goes on in an end with a group of its own.
                let end = self.live[at].end.as_ref();
                let end = end.map(|end| end.tail.map_or(end.stop, |(place, _)| place));
                cap = match (cap, end) {
                    (Some(cap), Some(end)) => Some(cap.min(end)),
                    (cap, end) => cap.or(end),
                };
            }
        }
    }

    /// Whose list of what it contains counts for the innermost item, and the one that
    /// "containedin" of others can name.
    fn owner(&self) -> (usize, usize) {
        let owner = self.live.iter().rev().find(|live| {
            let item = self.item(live.item);
            !item.traits.transparent || item.contains.is_some()
        });
        // Measured: what is transparent with no list of its own counts as what is around it.
        let top = owner.or(self.live.first());
        let owner = owner.map_or(NONE, |live| live.item);
        (owner, top.map_or(NONE, |live| live.item))
    }
    /// Whether an item can start at a byte, for what is colored without rules.
    fn fits(&self, own: &Traits, col: usize, is_word: bool) -> bool {
        if !self.live.is_empty() || !self.shines {
            return true;
        }
        let at = self.base.partition_point(|span| span.to as usize <= col);
        let Some(span) = self.base.get(at).filter(|span| span.from as usize <= col) else {
            return !own.contained;
        };
        let kind = usize::from(span.kind);
        if own.kinds[kind / 64] >> (kind % 64) & 1 != 0 {
            return true;
        }
        if own.contained || (span.from as usize) < col {
            return false;
        }
        // A word of the language comes before a match.
        let named =
            b"TcrlokxYstdBPiDp".contains(&span.kind) && self.line[col].is_ascii_alphabetic();
        is_word || !named
    }
    /// The next word at a byte or after it that is one of an item, and where it ends.
    fn word(&self, col: usize, only: Option<&Groups>, tag: usize) -> Option<(usize, usize, usize)> {
        if self.rules.words.is_empty() {
            return None;
        }
        let line = self.line;
        let is_word = |at: usize| {
            let unit = line.get(at..)?.units().next()?;
            let c = match unit {
                bu_bytes::Unit::Scalar(c) => c,
                _ => return Some((false, unit.width())),
            };
            Some((classes::class(c) > 1, unit.width()))
        };
        let (owner, top) = self.owner();
        let mut at = col;
        // Within a word there is no start of one.
        let before = line[..at.min(line.len())].units().next_back();
        let inside = before
            .is_some_and(|unit| matches!(unit, bu_bytes::Unit::Scalar(c) if classes::class(c) > 1));
        if inside {
            while let Some((true, width)) = is_word(at) {
                at += width;
            }
            if only.is_some() && at > col {
                return None;
            }
        }
        loop {
            while let Some((false, width)) = is_word(at) {
                if only.is_some() {
                    return None;
                }
                at += width;
            }
            let from = at;
            while let Some((true, width)) = is_word(at) {
                at += width;
            }
            if from == at {
                return None;
            }
            if at - from <= LONGEST {
                let word = &line[from..at];
                for (n, table) in self.rules.tables.iter().enumerate() {
                    if table.is_empty() {
                        continue;
                    }
                    let list = match n {
                        0 => table.get(word),
                        _ => table.get(&lower(word)),
                    };
                    let fits = |own: &&usize| {
                        let traits = &self.rules.words[**own].traits;
                        match only {
                            Some(groups) => self.rules.holds(groups, tag, traits),
                            None => {
                                let bare = top == NONE && self.shines;
                                (self.rules.can_start(traits, owner, top)
                                    || bare && traits.kinds != [0; 4])
                                    && self.fits(traits, from, true)
                            }
                        }
                    };
                    if let Some(own) = list.and_then(|list| list.iter().rev().find(fits)) {
                        return Some((from, at, *own));
                    }
                }
            }
            if only.is_some() {
                return None;
            }
        }
    }

    /// The groups that can come next, and the traits of the item before them.
    fn next_groups(&self, next: Next) -> (&'a Groups, &'a Traits) {
        let traits = match next {
            Next::Item(at) => &self.rules.items[at].traits,
            Next::Word(at) => &self.rules.words[at].traits,
        };
        const NOTHING: &Groups = &Groups::These(Vec::new());
        (traits.next.as_ref().unwrap_or(NOTHING), traits)
    }

    /// Give a part of the line the look of what is open there.
    fn paint(&mut self, from: usize, to: usize) {
        self.note(from, to, None);
        if !self.wants {
            return;
        }
        let mut at = from;
        while at < to {
            let face = self.face(at, to, false);
            let mut open = self.live.iter().rev().map(|live| self.item(live.item));
            let top = open.find(|item| !item.traits.transparent);
            let spells = top.is_none_or(|item| self.rules.spells(item.contains.as_ref()));
            self.put(at, face.end, face.group, face.hide, spells);
            at = face.end;
        }
    }
    fn put(
        &mut self,
        from: usize,
        to: usize,
        group: Option<usize>,
        hide: Option<(u32, u32)>,
        spells: bool,
    ) {
        if from >= to || group.is_none() && hide.is_none() {
            return;
        }
        let span = Span {
            from: from as u32,
            to: to as u32,
            kind: 0,
            group: group.map_or(0, |group| group as u32 + 1),
            hide: hide.map_or(0, |hide| hide.0),
            sign: hide.map_or(0, |hide| hide.1),
            spells,
        };
        match self.out.last_mut() {
            Some(last)
                if last.to == span.from
                    && (last.group, last.hide, last.sign, last.spells)
                        == (span.group, span.hide, span.sign, spells) =>
            {
                last.to = span.to;
            }
            _ => self.out.push(span),
        }
    }
    /// What shows at a byte, and up to where that is so. What is transparent can count too.
    fn face(&self, at: usize, to: usize, raw: bool) -> Face {
        let mut end = to;
        let mut until = |place: Point| {
            if place.0 == 0 && place.1 > at {
                end = end.min(place.1);
            }
        };
        let here = (0, at);
        let (mut group, mut hide) = (None, None);
        let (mut seen, mut through) = (false, false);
        for (n, live) in self.live.iter().rev().enumerate() {
            let item = self.item(live.item);
            until(live.shown);
            let mut own = None;
            let mut part = (live.number, live.hides);
            let mut ends = false;
            if let Some((place, group)) = live.head {
                until(place);
                if here < place && live.shown <= here {
                    (own, ends) = (Some(group), true);
                    // Measured: the character is only for what comes after it.
                    let hides = live.hides || item.concealends;
                    seen = true;
                    hide = hide.or(hides.then_some((live.head_number, 0)));
                }
            }
            if let Some(close) = &live.end {
                until(close.shown);
                if let Some((place, group)) = close.tail.filter(|_| n == 0) {
                    until(place);
                    if here >= place && own.is_none() {
                        (own, ends) = ((here < close.shown).then_some(group), true);
                        let hides = item.traits.conceal || item.concealends;
                        part = (live.tail_number, hides);
                    }
                }
            }
            let end = live.end.as_ref();
            let within = live.shown <= here && end.is_none_or(|close| here < close.shown);
            // Measured: what is transparent looks as the item around it does, also where that
            // one shows nothing itself.
            if own.is_none() && !ends && (within || through) {
                match raw || !item.traits.transparent {
                    true => own = Some(item.traits.group),
                    false => through = true,
                }
            }
            group = group.or(own);
            if !seen && (within || own.is_some()) {
                seen = true;
                let sign = item.traits.sign.map_or(0, u32::from);
                hide = part.1.then_some((part.0, sign));
            }
        }
        Face { group, hide, end }
    }
    /// Remember the stack for a place that somebody asked for, with a word on top of it.
    fn note(&mut self, from: usize, to: usize, word: Option<usize>) {
        let Some(at) = self.probe.as_ref().map(|probe| probe.at) else {
            return;
        };
        if !(from..to).contains(&at) || self.stuck == Some(at) {
            return;
        }
        let here = (0, at);
        let mut stack = Vec::new();
        for (n, live) in self.live.iter().enumerate() {
            // Measured: the group of the start is in the region, that of the end is not.
            let own = self.item(live.item).traits.group;
            // An end that something in the region goes over is none.
            let last = n + 1 == self.live.len();
            let tail = live.end.as_ref().filter(|_| last).and_then(|end| end.tail);
            let tail = tail.filter(|(place, _)| here >= *place);
            stack.push(tail.map_or(own, |(_, group)| group));
            let empty = live.began == Some(at) && live.head.is_some_and(|(place, _)| here == place);
            let head = live.head.filter(|(place, _)| here < *place || empty);
            stack.extend(head.map(|(_, group)| group));
        }
        stack.extend(word);
        let group = word.or_else(|| self.face(at, at + 1, true).group);
        if let Some(probe) = &mut self.probe {
            (probe.stack, probe.group) = (stack, group);
        }
    }

    /// Close the items that end at a byte or before it.
    fn settle(&mut self, col: usize) {
        while let Some(top) = self.live.last() {
            let Some(end) = top.end.clone().filter(|end| end.stop <= (0, col)) else {
                break;
            };
            let done = top.item;
            if top.began == Some(col) {
                if self.done.0 != col {
                    self.done = (col, Vec::new());
                }
                self.done.1.push((done, top.piece));
                if self.item(done).traits.next.is_none() && self.stuck != Some(col) {
                    self.note(col, col + 1, None);
                    self.stuck = Some(col);
                }
            }
            self.live.pop();
            let item = self.item(done);
            // Measured: an empty line is skipped here too, if an empty match in it is what ends.
            let goes_on = !self.line.is_empty() || item.traits.skipempty;
            let goes_on = goes_on && item.traits.next.is_some();
            self.next = goes_on.then_some(Next::Item(done));
            self.count();
            let Some(at) = self.live.len().checked_sub(1) else {
                break;
            };
            let outer = self.item(self.live[at].item);
            if !outer.region {
                continue;
            }
            let known = self.live[at].end.as_ref();
            let known = known.is_some_and(|end| end.from >= (0, col) || end.cut);
            let held = outer.keepend && !item.extend && self.live[at].end.is_some();
            if end.eol && col > 0 && col >= self.line.len() && !held {
                // Vim's reference manual, :syn-excludenl: it goes on in the next line.
                self.live[at].end = None;
                self.live[at].body = (1, 0);
            } else if known || held {
                continue;
            } else {
                self.close(at, col);
            }
            self.cut();
        }
    }
    /// Count the folds that are open.
    fn count(&mut self) {
        let closed = |live: &Live| live.end.as_ref().is_some_and(|end| end.stop <= (0, 0));
        let open = self
            .live
            .iter()
            .filter(|live| self.item(live.item).fold && !closed(live));
        let open = open.count();
        if open > self.folds.end {
            self.folds.least = self.folds.least.min(self.folds.end);
        }
        self.folds.end = open;
    }

    fn open(&mut self, at: usize, hit: &Hit) {
        let mut live = self.live_of(at, hit);
        let item = self.item(at);
        self.numbers += 1;
        live.number = self.numbers;
        if live.head.is_some() {
            self.numbers += 1;
            live.head_number = self.numbers;
        }
        // Measured: all in what is concealed is so too, but for a region that starts later.
        let around = self.live.last().filter(|live| live.hides);
        let inner = !item.region || item.traits.transparent;
        let around = around.is_some_and(|around| inner || around.began == live.began);
        live.hides = item.traits.conceal || around;
        self.live.push(live);
        self.stuck = None;
        self.next = None;
        self.count();
        if item.region {
            self.close(self.live.len() - 1, 0);
        }
        self.cut();
    }
    /// A word gets its look.
    fn take_word(&mut self, from: usize, to: usize, own: usize) {
        let traits = &self.rules.words[own].traits;
        self.stuck = None;
        self.note(from, to, Some(traits.group));
        self.numbers += 1;
        if self.wants {
            let group = match traits.transparent {
                true => self.face(from, to, false).group,
                false => Some(traits.group),
            };
            let hides = traits.conceal || self.live.last().is_some_and(|live| live.hides);
            let sign = traits.sign.map_or(0, u32::from);
            let hide = hides.then_some((self.numbers, sign));
            self.put(from, to, group, hide, self.rules.spells(None));
        }
        self.next = traits.next.as_ref().map(|_| Next::Word(own));
        // Measured: a region does not end in a word that it contains.
        let Some(at) = self.live.len().checked_sub(1) else {
            return;
        };
        let end = self.live[at].end.as_ref().filter(|end| !end.cut);
        if end.is_some_and(|end| end.from < (0, to)) && !self.item(self.live[at].item).keepend {
            self.close(at, to);
            self.cut();
        }
    }

    /// Read a line that starts in a state. Returns the one that the next line starts in.
    pub fn line(&mut self, state: State) -> State {
        (self.live, self.next) = (state.live, state.next);
        self.numbers = 0;
        self.count();
        (self.folds.start, self.folds.least) = (self.folds.end, self.folds.end);
        let len = self.line.len();
        for at in 0..self.live.len() {
            let live = &self.live[at];
            let item = self.item(live.item);
            let last = at + 1 == self.live.len();
            if live.end.is_none() && (last || item.keepend) {
                self.close(at, 0);
            }
        }
        self.cut();
        if len == 0 {
            if let Some(next) = self.next {
                // Vim's reference manual, :syn-skipempty.
                if !self.next_groups(next).1.skipempty {
                    self.next = None;
                }
            }
        }
        let mut col = 0;
        loop {
            let hollow = |top: &Live| {
                top.began == Some(col) && top.end.as_ref().is_some_and(|end| end.stop <= (0, col))
            };
            if self.live.last().is_some_and(hollow) {
                // Measured: what it contains can start in it all the same.
                if let Some((from, to, own)) = self.word(col, None, 0).filter(|own| own.0 == col) {
                    self.take_word(from, to, own);
                    col = to;
                    continue;
                }
                if let Some((at, hit)) = self.first(col).filter(|(_, hit)| hit.at == col) {
                    self.open(at, &hit);
                    continue;
                }
            }
            self.settle(col);
            if self.live.len() >= DEEPEST {
                self.paint(col, len);
                break;
            }
            // Measured: nothing comes next in the end of a region that has a group of its own.
            let tail = self.live.last().and_then(|top| top.end.as_ref()?.tail);
            if tail.is_some_and(|(place, _)| place <= (0, col)) {
                self.next = None;
            }
            if let Some(next) = self.next {
                let (groups, own) = self.next_groups(next);
                if let Some((from, to, word)) = self.word(col, Some(groups), own.tag) {
                    self.take_word(from, to, word);
                    col = to;
                    continue;
                }
                let items = (0..self.rules.items.len()).rev();
                let items = items.filter(|at| {
                    self.rules
                        .holds(groups, own.tag, &self.rules.items[*at].traits)
                });
                let starts = |at: usize| 0..self.rules.items[at].starts.len();
                let starts: Vec<_> = items
                    .flat_map(|at| starts(at).map(move |n| (at, n)))
                    .collect();
                let found = starts.into_iter().find_map(|start| {
                    let hit = self.hit(start, col).filter(|hit| hit.at == col)?;
                    (!self.again(start, col)).then_some((start.0, hit))
                });
                if let Some((at, hit)) = found {
                    self.open(at, &hit);
                    continue;
                }
                if col < len && own.skipwhite && is_blank(self.line[col]) {
                    self.paint(col, col + 1);
                    col += 1;
                    continue;
                }
                if col < len || !(own.skipnl || own.skipempty) {
                    self.next = None;
                }
            }
            if col < len && self.stuck == Some(col) {
                let next = self.after(col);
                self.paint(col, next);
                col = next;
                continue;
            }
            if col > len || col == len && len > 0 {
                break;
            }
            if len == 0 {
                self.note(0, 1, None);
            }
            let top = self.live.last();
            let tail = top.and_then(|top| top.end.as_ref()?.tail.map(|(place, _)| place));
            let head = top.and_then(|top| top.head.map(|(place, _)| place));
            let stop = top.and_then(|top| top.end.as_ref().map(|end| end.stop));
            let stop = stop.map_or(len, |(row, stop)| if row > 0 { len } else { stop.min(len) });
            // Nothing starts in the start or the end of a region that has a group of its own.
            let from = match head {
                Some((0, head)) => col.max(head),
                Some(_) => len + 1,
                None => col,
            };
            let limit = tail
                .filter(|tail| tail.0 == 0)
                .map_or(stop, |tail| tail.1.min(stop));
            let open = len == 0 && top.is_none_or(|top| top.end.is_none());
            let (mut hit, mut word) = (None, None);
            if from <= limit {
                hit = self.first(from).filter(|(_, hit)| hit.at < limit || open);
                if from < limit {
                    word = self.word(from, None, 0).filter(|word| word.0 < limit);
                }
            }
            let word = word.filter(|word| hit.as_ref().is_none_or(|(_, hit)| word.0 <= hit.at));
            if let Some((from, to, own)) = word {
                self.paint(col, from);
                self.take_word(from, to, own);
                col = to;
                continue;
            }
            if let Some((at, hit)) = hit {
                self.paint(col, hit.at);
                col = hit.at;
                self.open(at, &hit);
                continue;
            }
            if let Some((0, tail)) = tail.filter(|tail| (col..stop).contains(&tail.1)) {
                self.paint(col, tail);
                self.numbers += 1;
                let number = self.numbers;
                self.live
                    .iter_mut()
                    .next_back()
                    .iter_mut()
                    .for_each(|top| top.tail_number = number);
                col = tail;
            }
            self.paint(col, stop);
            if stop >= len {
                // What ends right at the end of the line.
                let done = self.live.last().and_then(|top| top.end.as_ref());
                if done.is_some_and(|end| end.stop <= (0, len)) {
                    col = len;
                    continue;
                }
                break;
            }
            col = stop;
        }
        self.leave()
    }
    /// The first item that starts at a byte or after it, and how.
    fn first(&mut self, col: usize) -> Option<(usize, Hit)> {
        let (owner, top) = self.owner();
        let allowed = self.rules.allowed(owner, top, self.shines);
        let mut best: Option<(usize, Hit)> = None;
        // Measured: of the patterns of a region the first one comes first, but of the items the
        // last one.
        let starts = |at: usize| 0..self.rules.items[at].starts.len();
        let starts: Vec<_> = (allowed.iter().rev())
            .flat_map(|&at| starts(at).map(move |n| (at, n)))
            .collect();
        for start in starts {
            let mut from = col;
            loop {
                let hit = if from == col {
                    self.hit(start, from)
                } else {
                    self.look_for(start, from)
                };
                let Some(hit) =
                    hit.filter(|hit| best.as_ref().is_none_or(|best| hit.at < best.1.at))
                else {
                    break;
                };
                if !self.again(start, hit.at)
                    && self.fits(&self.item(start.0).traits, hit.at, false)
                {
                    best = Some((start.0, hit));
                    break;
                }
                from = self.after(hit.at);
                if from > self.line.len() {
                    break;
                }
            }
        }
        best
    }

    /// What the next line starts in.
    fn leave(&mut self) -> State {
        let below = |(row, col): Point| match row {
            0 => (0, 0),
            row => (row - 1, col),
        };
        let mut live = std::mem::take(&mut self.live);
        // Measured: a region of one line ends with it, whatever it contains.
        while live.last().is_some_and(|top| self.item(top.item).oneline) {
            live.pop();
        }
        // What was closed in the line is gone, but for what a region around it hides.
        for own in &mut live {
            (own.began, own.piece) = (None, 0);
            own.shown = below(own.shown);
            own.body = below(own.body);
            own.head = own
                .head
                .filter(|(place, _)| place.0 > 0)
                .map(|(place, group)| (below(place), group));
            // A match that something in it goes on after ends with that.
            let region = self.rules.items[own.item].region;
            let ends = own.end.take().filter(|end| end.stop.0 > 0 || !region);
            own.end = ends.map(|end| End {
                from: below(end.from),
                stop: below(end.stop),
                shown: below(end.shown),
                tail: end.tail.map(|(place, group)| (below(place), group)),
                ..end
            });
        }
        State {
            live,
            next: self.next.take(),
        }
    }
    /// The parts of the line that a rule colors, over those that vi colors without one.
    pub fn spans(&mut self) -> Vec<Span> {
        let own = std::mem::take(&mut self.out);
        let mut all = Vec::new();
        let mut base = self.base.iter().copied().peekable();
        for span in own {
            while let Some(under) = base.peek_mut().filter(|under| under.from < span.to) {
                if under.from < span.from {
                    let to = under.to.min(span.from);
                    all.push(Span { to, ..*under });
                }
                if under.to <= span.to {
                    if span.group == 0 && under.to > span.from {
                        let from = under.from.max(span.from);
                        all.push(Span {
                            from,
                            hide: span.hide,
                            sign: span.sign,
                            ..*under
                        });
                    }
                    base.next();
                } else {
                    under.from = span.to;
                    break;
                }
            }
            if span.group > 0 || span.hide > 0 {
                all.push(span);
            }
        }
        all.extend(base);
        all.sort_by_key(|span| (span.from, span.to));
        all
    }
}

/// Go some characters on in a line, or back.
fn step(line: &[u8], from: usize, count: i64) -> usize {
    let mut at = from;
    for _ in 0..count.unsigned_abs().min(line.len() as u64 + 1) {
        let unit = match count > 0 {
            true => line.get(at..).and_then(|rest| rest.units().next()),
            false => line.get(..at).and_then(|rest| rest.units().next_back()),
        };
        let Some(unit) = unit else { break };
        match count > 0 {
            true => at += unit.width(),
            false => at -= unit.width(),
        }
    }
    at
}
