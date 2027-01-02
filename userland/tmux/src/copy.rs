//! Copy mode: the text of a pane and its history, to look through, search, and copy from. Output of commands is
//! shown in the same way.
use crate::{
    cell::{Glyph, Look},
    format::{self, Context},
    history::{self, Line},
    keys::Key,
    model::{Pane, Place, Server},
    mouse::{Drag, Event},
    queue::State,
    terminal::Screen,
    text,
};
use bu_regex::Regex;

/// How long a line takes while the mouse selects past an edge.
const STEP: std::time::Duration = std::time::Duration::from_millis(50);

/// What the options say about moving and selecting.
#[derive(Clone, Debug, Default)]
pub struct Rules {
    pub vi: bool,
    pub separators: String,
    pub wraps: bool,
}

/// A place in the text: a column, and a line counted from the start.
type Spot = (usize, usize);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Unit {
    Char,
    /// Whole words or lines from the one between these places on.
    Word(Spot, Spot),
    Line(Spot, Spot),
}

#[derive(Clone, Copy, Debug)]
struct Selection {
    start: Spot,
    /// Where it ends when it no longer follows the cursor.
    end: Option<Spot>,
    unit: Unit,
    /// For words and lines: the cursor went out of them at their top.
    above: bool,
    /// The start follows the cursor, and not the end.
    flipped: bool,
}

/// A match: where it begins, and how many columns it takes, maybe in more than one row.
#[derive(Clone, Copy, Debug)]
struct Hit {
    at: Spot,
    len: usize,
}

struct Search {
    text: String,
    regular: bool,
    up: bool,
    hits: Vec<Hit>,
    /// The matches are shown.
    shown: bool,
    /// The cursor went past the match.
    passed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Jump {
    to: char,
    up: bool,
    before: bool,
}

pub struct Copy {
    /// It shows what a command printed.
    pub view: bool,
    source: u32,
    lines: Vec<Line>,
    /// When the lines of the history came, by the first line of each time.
    times: Vec<(usize, i64)>,
    w: usize,
    h: usize,
    x: usize,
    y: usize,
    /// How many lines are below what is shown.
    pub scroll: usize,
    /// The column that moves up and down keep to, and the length of the line where it was. A place at the end of a line does not change it.
    keeps: (usize, usize),
    selection: Option<Selection>,
    rectangle: bool,
    mark: Option<Spot>,
    /// Where the cursor was at first, which is the mark until there is another one.
    entry: Spot,
    /// How many empty rows there are because the pane became larger.
    added: usize,
    search: Option<Search>,
    /// Where an incremental search began.
    began: Option<(Spot, usize)>,
    jump: Option<Jump>,
    hides: bool,
    /// It ends when it comes to the bottom.
    leaves: bool,
    /// How many lines were printed, also empty ones, if this shows such text.
    printed: usize,
    /// How often the next command is to run.
    pub count: Option<usize>,
}

/// What a command of copy mode asks of the server.
enum Then {
    Stay,
    Leave,
}

impl Copy {
    pub fn new(pane: &Pane, w: usize, h: usize) -> Self {
        let mut copy = Self {
            view: false,
            source: pane.id,
            lines: Vec::new(),
            times: Vec::new(),
            w,
            h,
            x: 0,
            y: 0,
            scroll: 0,
            keeps: (0, 0),
            selection: None,
            rectangle: false,
            mark: None,
            entry: (0, 0),
            added: 0,
            search: None,
            began: None,
            jump: None,
            hides: false,
            leaves: false,
            printed: 0,
            count: None,
        };
        copy.take(pane);
        let (x, y) = pane.vt.cursor();
        (copy.x, copy.y) = (x, y.min(h - 1));
        if (w, h) != pane.size() {
            copy.fit(w, h);
        }
        copy.entry = copy.spot();
        copy
    }

    /// An empty one, for what commands print.
    pub fn new_view(pane: u32, w: usize, h: usize) -> Self {
        Self {
            view: true,
            source: pane,
            lines: vec![Line::new(&[], false); h],
            times: Vec::new(),
            w,
            h,
            x: 0,
            y: 0,
            scroll: 0,
            keeps: (0, 0),
            selection: None,
            rectangle: false,
            mark: None,
            entry: (0, 0),
            added: 0,
            search: None,
            began: None,
            jump: None,
            hides: false,
            leaves: false,
            printed: 0,
            count: None,
        }
    }

    /// Take the text that a pane has now.
    fn take(&mut self, pane: &Pane) {
        self.lines = pane.history.lines.iter().cloned().collect();
        let first = pane.history.first();
        self.times = pane
            .history
            .times
            .iter()
            .map(|&(number, time)| (number.saturating_sub(first) as usize, time))
            .collect();
        for y in 0..pane.size().1 {
            let row = pane.row(y);
            self.lines.push(Line::new(
                &history::text_of(&pane.vt, row),
                history::continues(&pane.vt, row),
            ));
        }
        (self.w, self.h) = pane.size();
    }

    /// Put lines after the ones there are, for the output of a command.
    pub fn add(&mut self, text: &str) {
        let empty = self
            .lines
            .iter()
            .rposition(|line| !line.text().is_empty() || line.is_wrapped())
            .map_or(0, |at| at + 1);
        // What was printed as an empty line stays.
        self.lines
            .truncate(empty.max(self.lines.len().min(self.printed)));
        for line in text.lines() {
            let mut glyphs = Vec::new();
            let mut look = Look::default();
            let mut rest = line;
            while let Some(c) = rest.chars().next() {
                if let Some((change, after)) = rest
                    .strip_prefix("\x1b[")
                    .and_then(|rest| rest.split_once('m'))
                    .filter(|(codes, _)| {
                        codes
                            .bytes()
                            .all(|byte| byte.is_ascii_digit() || matches!(byte, b';' | b':'))
                    })
                {
                    apply_sgr(&mut look, change);
                    rest = after;
                    continue;
                }
                rest = &rest[c.len_utf8()..];
                match c {
                    '\t' => loop {
                        crate::cell::push(&mut glyphs, ' ', look);
                        if glyphs.len() % 8 == 0 {
                            break;
                        }
                    },
                    c if c.is_control() => {}
                    c => {
                        crate::cell::push(&mut glyphs, c, look);
                    }
                }
            }
            wrap(&glyphs, self.w, &mut self.lines);
        }
        self.times = vec![(0, crate::model::now())];
        self.printed = self.lines.len();
        while self.lines.len() < self.h {
            self.lines.push(Line::new(&[], false));
        }
        self.mark = None;
        // The first line is on top.
        self.scroll = self.past();
        (self.x, self.y) = (0, 0);
    }

    /// The lines before the last screen.
    fn past(&self) -> usize {
        self.lines.len() - self.h
    }
    fn top(&self) -> usize {
        self.past() - self.scroll
    }
    fn line(&self) -> usize {
        self.top() + self.y
    }
    fn spot(&self) -> Spot {
        (self.x, self.line())
    }
    fn last(&self) -> usize {
        self.lines.len() - 1
    }

    fn glyphs(&self, line: usize) -> Vec<Glyph> {
        self.lines.get(line).map(Line::glyphs).unwrap_or_default()
    }

    /// The columns of a line up to its last character that is no space.
    fn len(&self, line: usize) -> usize {
        let glyphs = self.glyphs(line);
        if self.lines[line].is_wrapped() {
            return glyphs.len().max(self.w.min(glyphs.len()));
        }
        glyphs
            .iter()
            .rposition(|glyph| glyph.ch != ' ' || glyph.width == 0)
            .map_or(0, |at| at + 1)
    }

    fn is_wrapped(&self, line: usize) -> bool {
        self.lines.get(line).is_some_and(Line::is_wrapped)
    }

    /// Go to a place, and scroll if it cannot be seen.
    fn go(&mut self, (x, line): Spot) {
        let line = line.min(self.last());
        self.x = x;
        let top = self.top();
        if line < top {
            (self.scroll, self.y) = (self.past() - line, 0);
        } else if line >= top + self.h {
            (self.scroll, self.y) = (self.past() + self.h - 1 - line, self.h - 1);
        } else {
            self.y = line - top;
        }
    }

    /// Go to a place. One that cannot be seen comes with a quarter of the rows below it.
    fn go_far(&mut self, spot: Spot) {
        let (top, past) = (self.top(), self.past());
        if (top..top + self.h).contains(&spot.1) {
            return self.go(spot);
        }
        let top = if spot.1 < self.h {
            0
        } else {
            spot.1 - (self.h - self.h / 4)
        }
        .min(past);
        self.scroll = past - top;
        self.go(spot);
    }

    fn free(&self) -> bool {
        self.rectangle && self.selection.is_some()
    }

    /// Move up or down by lines, in the same column if the line has it.
    fn vertical(&mut self, pages: bool, to: impl FnOnce(&mut Self)) {
        let len = self.len(self.line());
        if self.x != len {
            self.keeps = (self.x, len);
        }
        let (at, len) = self.keeps;
        to(self);
        if self.free() {
            if pages {
                self.x = at;
            }
            return;
        }
        let line = self.line();
        let new = self.len(line);
        self.x = if at >= len || at > new { new } else { at };
        self.leave_half();
    }

    /// The second half of a wide character is no place.
    fn leave_half(&mut self) {
        let glyphs = self.glyphs(self.line());
        while self.x > 0 && glyphs.get(self.x).is_some_and(|glyph| glyph.width == 0) {
            self.x -= 1;
        }
    }

    /// Whole lines are selected up to the side where the cursor went out of them.
    fn at_side(&mut self, before: usize) {
        let line = self.line();
        let Some(Selection {
            unit: Unit::Line(from, to) | Unit::Word(from, to),
            end: None,
            above,
            ..
        }) = &mut self.selection
        else {
            return;
        };
        if line < from.1 || line == 0 && before == 0 {
            *above = true;
        } else if line > to.1 {
            *above = false;
        }
        self.x = if *above { 0 } else { self.len(line) };
    }

    fn up(&mut self, scrolls_only: bool) {
        let before = self.line();
        if before == 0 {
            return self.at_side(before);
        }
        self.vertical(false, |copy| {
            if copy.y > 0 && !scrolls_only {
                copy.y -= 1;
            } else if copy.scroll < copy.past() {
                copy.scroll += 1;
            }
        });
        self.at_side(before);
    }

    fn down(&mut self, scrolls_only: bool) {
        self.vertical(false, |copy| {
            if copy.y < copy.h - 1 && !scrolls_only {
                copy.y += 1;
            } else if copy.scroll > 0 {
                copy.scroll -= 1;
            }
        });
        self.at_side(1);
    }

    fn page(&mut self, down: bool, half: bool) {
        let count = if half {
            (self.h / 2).max(1)
        } else {
            self.h.saturating_sub(2).max(1)
        };
        self.vertical(true, |copy| {
            if down {
                if copy.scroll < count {
                    copy.y = (copy.y + count).min(copy.h - 1);
                }
                copy.scroll = copy.scroll.saturating_sub(count);
            } else if count <= copy.past() - copy.scroll {
                copy.scroll += count;
            } else {
                // The first page is not whole, and the cursor goes up by one all the same.
                copy.scroll = copy.past();
                copy.y = copy.y.saturating_sub(count);
            }
        });
        let line = self.line();
        if !self.free() && self.x >= self.len(line) && self.is_wrapped(line) {
            // The end of a line that goes on is where its text ends.
            let line = self.last_of(line);
            self.go((self.len(line), line));
        }
    }

    fn left(&mut self) {
        if self.x > 0 {
            self.x -= 1;
            self.leave_half();
        } else if self.line() > 0 {
            let line = self.line() - 1;
            self.go((self.len(line), line));
        }
    }

    fn right(&mut self) {
        let len = if self.free() {
            self.w
        } else {
            self.len(self.line())
        };
        if self.x < len {
            self.x += 1;
            let glyphs = self.glyphs(self.line());
            while glyphs.get(self.x).is_some_and(|glyph| glyph.width == 0) {
                self.x += 1;
            }
        } else if self.line() < self.last() && !self.free() {
            self.go((0, self.line() + 1));
        }
    }

    /// The first line of the text that goes on in a line.
    fn first_of(&self, mut line: usize) -> usize {
        while line > 0 && self.is_wrapped(line - 1) {
            line -= 1;
        }
        line
    }
    fn last_of(&self, mut line: usize) -> usize {
        while line < self.last() && self.is_wrapped(line) {
            line += 1;
        }
        line
    }

    fn at(&self, (x, line): Spot) -> char {
        self.glyphs(line).get(x).map_or(' ', |glyph| glyph.ch)
    }

    /// What a character is for moves by words: 0 for a space, 1 for a separator, and 2 for all others.
    fn class(c: char, separators: &str) -> u8 {
        if c == ' ' || c == '\t' {
            0
        } else if separators.contains(c) {
            1
        } else {
            2
        }
    }

    /// The next place in the text, over the ends of lines.
    fn after(&self, (x, line): Spot) -> Option<Spot> {
        if x + 1 < self.len(line).max(1) {
            return Some((x + 1, line));
        }
        (line < self.last()).then_some((0, line + 1))
    }
    fn before(&self, (x, line): Spot) -> Option<Spot> {
        if x > 0 {
            return Some((x - 1, line));
        }
        let line = line.checked_sub(1)?;
        Some((self.len(line).saturating_sub(1), line))
    }

    /// Whether a word can go on from one place to the next one.
    fn joins(&self, from: Spot, to: Spot) -> bool {
        from.1 == to.1 || self.is_wrapped(from.1.min(to.1))
    }

    fn next_word(&mut self, separators: &str) {
        let mut at = self.spot();
        let first = Self::class(self.at(at), separators);
        // The cursor stays behind the last place.
        let end = (self.len(self.last()).max(1), self.last());
        if first != 0 && at.0 < self.len(at.1) {
            loop {
                let Some(next) = self.after(at) else {
                    return self.go(end);
                };
                let joined = self.joins(at, next);
                at = next;
                if !joined || Self::class(self.at(at), separators) != first {
                    break;
                }
            }
        }
        while Self::class(self.at(at), separators) == 0 {
            match self.after(at) {
                Some(next) => at = next,
                None => return self.go(end),
            }
        }
        self.go(at);
    }

    /// Where the word ends that comes from a place on: on its last character with vi keys, and behind it without.
    fn word_end(&self, from: Spot, rules: &Rules, separators: &str) -> Spot {
        let end = (self.len(self.last()), self.last());
        let mut at = from;
        // Without vi keys the cursor ends behind a character, also where there is none.
        let end = (end.0 + usize::from(!rules.vi), end.1);
        // In vi the cursor is on the last character, and moves on from there.
        if rules.vi {
            match self.after(at) {
                Some(next) => at = next,
                None => return end,
            }
        }
        while Self::class(self.at(at), separators) == 0 {
            match self.after(at) {
                Some(next) => at = next,
                None => return end,
            }
        }
        let class = Self::class(self.at(at), separators);
        while let Some(next) = self.after(at) {
            if !self.joins(at, next) || Self::class(self.at(next), separators) != class {
                break;
            }
            at = next;
        }
        if rules.vi {
            at
        } else {
            (at.0 + 1, at.1)
        }
    }

    /// Where the word starts that is before a place.
    fn word_start(&self, from: Spot, separators: &str) -> Spot {
        let Some(mut at) = self.before(from) else {
            return from;
        };
        while Self::class(self.at(at), separators) == 0 {
            match self.before(at) {
                Some(next) => at = next,
                None => return (0, 0),
            }
        }
        let class = Self::class(self.at(at), separators);
        while let Some(next) = self.before(at) {
            if !self.joins(next, at) || Self::class(self.at(next), separators) != class {
                break;
            }
            at = next;
        }
        at
    }

    fn next_word_end(&mut self, rules: &Rules, separators: &str) {
        self.go(self.word_end(self.spot(), rules, separators));
    }
    fn previous_word(&mut self, separators: &str) {
        self.go(self.word_start(self.spot(), separators));
    }

    /// The word around a place: its first character, and the one after its last.
    fn word_at(&self, spot: Spot, separators: &str) -> (Spot, Spot) {
        // Between words it is the one before.
        let spot = if Self::class(self.at(spot), separators) == 0 {
            self.word_start(spot, separators)
        } else {
            spot
        };
        let class = Self::class(self.at(spot), separators);
        let (mut from, mut to) = (spot, spot);
        while let Some(next) = self.before(from).filter(|&next| {
            self.joins(next, from) && Self::class(self.at(next), separators) == class
        }) {
            from = next;
        }
        while let Some(next) = self
            .after(to)
            .filter(|&next| self.joins(to, next) && Self::class(self.at(next), separators) == class)
        {
            to = next;
        }
        (from, (to.0 + 1, to.1))
    }

    fn paragraph(&mut self, down: bool) {
        let mut line = self.line();
        let empty = |copy: &Self, line: usize| copy.len(line) == 0;
        if down {
            while line < self.last() && empty(self, line) {
                line += 1;
            }
            while line < self.last() && !empty(self, line) {
                line += 1;
            }
            self.go_far((self.len(line), line));
        } else {
            while line > 0 && empty(self, line) {
                line -= 1;
            }
            while line > 0 && !empty(self, line) {
                line -= 1;
            }
            self.go_far((0, line));
        }
    }

    fn bracket(&mut self, up: bool, rules: &Rules) {
        const PAIRS: [(char, char); 3] = [('{', '}'), ('[', ']'), ('(', ')')];
        let opens = |c: char| PAIRS.iter().find(|(open, _)| *open == c).copied();
        let closes = |c: char| PAIRS.iter().find(|(_, close)| *close == c).copied();
        let mut at = self.spot();
        if self.len(at.1) == 0 {
            return;
        }
        let mut up = up;
        if rules.vi && !up {
            // The first bracket of the line from the cursor on.
            loop {
                let c = self.at(at);
                if opens(c).is_some() {
                    break;
                }
                if closes(c).is_some() {
                    up = true;
                    break;
                }
                match self.after(at) {
                    Some(next) if self.joins(at, next) => at = next,
                    _ => return,
                }
            }
        }
        // One is looked for under the cursor, and beside it. Without one it is a move by a word.
        if up {
            if rules.vi && closes(self.at(at)).is_none() {
                return;
            }
            if closes(self.at(at)).is_none() && at.0 > 0 {
                at.0 -= 1;
            }
            let Some((open, close)) = closes(self.at(at)) else {
                return self.previous_word("}])");
            };
            let mut depth = 1;
            while let Some(next) = self.before(at) {
                at = next;
                let c = self.at(at);
                if c == close {
                    depth += 1;
                } else if c == open {
                    depth -= 1;
                }
                if depth == 0 {
                    return self.go(at);
                }
            }
            return;
        }
        if opens(self.at(at)).is_none() {
            at.0 += 1;
        }
        let Some((open, close)) = opens(self.at(at)) else {
            return self.next_word_end(rules, "{[(");
        };
        let mut depth = 1;
        while let Some(next) = self.after(at) {
            at = next;
            let c = self.at(at);
            if c == open {
                depth += 1;
            } else if c == close {
                depth -= 1;
            }
            if depth == 0 {
                return self.go(at);
            }
        }
    }

    fn jump(&mut self, jump: Jump) {
        let line = self.line();
        let glyphs = self.glyphs(line);
        let found = if jump.up {
            let end = if jump.before {
                self.x.saturating_sub(1)
            } else {
                self.x
            };
            glyphs[..end.min(glyphs.len())]
                .iter()
                .rposition(|glyph| glyph.ch == jump.to && glyph.width != 0)
        } else {
            let from = self.x + if jump.before { 2 } else { 1 };
            glyphs
                .iter()
                .skip(from)
                .position(|glyph| glyph.ch == jump.to && glyph.width != 0)
                .map(|at| at + from)
        };
        if let Some(at) = found {
            self.x = match (jump.before, jump.up) {
                (false, _) => at,
                (true, true) => at + 1,
                (true, false) => at - 1,
            };
        }
    }

    /// Find all matches of what is searched for.
    fn find(&self, text: &str, regular: bool) -> Vec<Hit> {
        let mut hits = Vec::new();
        if text.is_empty() {
            return hits;
        }
        // Capital letters are meant.
        let ignore = !text.chars().any(char::is_uppercase);
        let plain = |text: &str| {
            if ignore {
                text.to_lowercase()
            } else {
                text.to_owned()
            }
        };
        let needle = plain(text);
        let regex: Option<Regex> = if regular {
            match format::regex(text, ignore) {
                Some(regex) => Some(regex),
                None => return hits,
            }
        } else {
            None
        };
        let mut line = 0;
        while line < self.lines.len() {
            let end = self.last_of(line);
            let whole;
            let text = if end == line {
                self.lines[line].text()
            } else {
                whole = (line..=end)
                    .map(|line| self.lines[line].text())
                    .collect::<String>();
                &whole
            };
            let mut ranges = Vec::new();
            match &regex {
                Some(regex) => {
                    let mut from = 0;
                    while from <= text.len() {
                        let Ok(Some(found)) = regex.find_at_bytes(text.as_bytes(), from) else {
                            break;
                        };
                        if found.end > found.start {
                            ranges.push((found.start, found.end));
                        }
                        from = regex.after(text.as_bytes(), &found);
                    }
                }
                None => ranges.extend(
                    plain(text)
                        .match_indices(&needle)
                        .map(|(at, _)| (at, at + needle.len())),
                ),
            }
            if !ranges.is_empty() {
                let mut places = Vec::new();
                for line in line..=end {
                    let mut x = 0;
                    for c in self.lines[line].text().chars() {
                        let width = text::columns(c);
                        for _ in 0..c.len_utf8() {
                            places.push((x, line));
                        }
                        x += width;
                    }
                }
                let stop = places.last().map_or((0, line), |&(x, line)| (x + 1, line));
                places.push(stop);
                for (from, to) in ranges {
                    let (Some(&at), Some(&end)) = (places.get(from), places.get(to)) else {
                        continue;
                    };
                    let len = if at.1 == end.1 {
                        end.0 - at.0
                    } else {
                        (end.1 - at.1) * self.w + end.0 - at.0
                    };
                    hits.push(Hit { at, len });
                }
            }
            line = end + 1;
        }
        hits
    }

    /// Go to the next match. Whether there is one.
    fn search(&mut self, up: bool, rules: &Rules, again: bool) -> bool {
        let Some(mut search) = self.search.take() else {
            return false;
        };
        if search.hits.is_empty() || !again {
            search.hits = self.find(&search.text, search.regular);
        }
        let at = (self.line(), self.x);
        let key = |hit: &Hit| (hit.at.1, hit.at.0);
        // Without vi keys the cursor ends behind what it found, and may already be at the next one.
        let found = if up {
            search
                .hits
                .iter()
                .rev()
                .find(|hit| key(hit) < at)
                .or_else(|| search.hits.last().filter(|_| rules.wraps))
        } else {
            search
                .hits
                .iter()
                .find(|hit| key(hit) > at || !rules.vi && key(hit) == at)
                .or_else(|| search.hits.first().filter(|_| rules.wraps))
        };
        let found = found.map(|hit| {
            if up || rules.vi {
                hit.at
            } else {
                self.behind(hit)
            }
        });
        search.shown = !search.hits.is_empty();
        search.passed = !up && !rules.vi;
        self.search = Some(search);
        if let Some(spot) = found {
            self.go_far(spot);
        }
        found.is_some()
    }

    /// The place after a match.
    fn behind(&self, hit: &Hit) -> Spot {
        let end = hit.at.0 + hit.len;
        if end < self.w {
            (end, hit.at.1)
        } else {
            (
                end % self.w,
                (hit.at.1 + end / self.w).min(self.lines.len().saturating_sub(1)),
            )
        }
    }

    fn current_hit(&self) -> Option<usize> {
        let search = self.search.as_ref().filter(|search| search.shown)?;
        search.hits.iter().position(|hit| {
            let from = hit.at.1 * self.w + hit.at.0;
            (from..from + hit.len)
                .contains(&(self.line() * self.w + self.x).wrapping_sub(usize::from(search.passed)))
        })
    }

    /// Where the selection begins and ends. Whole words and lines have what they began with, and all up to the cursor.
    fn ends(&self, rules: &Rules) -> Option<(Spot, Spot)> {
        let selection = self.selection?;
        let key = |(x, line): Spot| (line, x);
        let spot = selection.end.unwrap_or(self.spot());
        let (from, to) = match selection.unit {
            Unit::Char => {
                return Some(if selection.flipped {
                    (spot, selection.start)
                } else {
                    (selection.start, spot)
                })
            }
            Unit::Word(from, to) | Unit::Line(from, to) => (from, to),
        };
        let lines = matches!(selection.unit, Unit::Line(..));
        Some(if key(spot) < key(from) {
            let begins = |spot: Spot| {
                spot.0 == 0
                    || Self::class(self.at((spot.0 - 1, spot.1)), &rules.separators)
                        != Self::class(self.at(spot), &rules.separators)
            };
            let starts = if lines {
                (0, spot.1)
            } else if self.len(spot.1) > 0 && begins(spot) {
                spot
            } else {
                self.word_start(spot, &rules.separators)
            };
            (starts, to)
        } else if key(spot) > key(to) {
            (
                from,
                if selection.end.is_some() {
                    spot
                } else if lines {
                    (self.len(spot.1), spot.1)
                } else {
                    self.word_end(spot, rules, &rules.separators)
                },
            )
        } else {
            (from, to)
        })
    }

    /// The selected part: the first place, and the one after the last.
    fn range(&self, rules: &Rules) -> Option<(Spot, Spot)> {
        let (a, b) = self.ends(rules)?;
        let (first, last) = if (b.1, b.0) >= (a.1, a.0) {
            (a, b)
        } else {
            (b, a)
        };
        Some((first, (last.0 + usize::from(rules.vi), last.1)))
    }

    /// The selected columns of a rectangle, and its lines.
    fn block(&self, rules: &Rules) -> Option<(usize, usize, usize, usize)> {
        let (a, b) = self.ends(rules)?;
        Some((a.0.min(b.0), a.0.max(b.0) + 1, a.1.min(b.1), a.1.max(b.1)))
    }

    fn part(&self, line: usize, from: usize, to: usize) -> String {
        let glyphs = self.glyphs(line);
        let mut out = String::new();
        for glyph in glyphs
            .get(from.min(glyphs.len())..to.min(glyphs.len()))
            .unwrap_or_default()
        {
            glyph.push_to(&mut out);
        }
        out
    }

    /// The text that is selected, or else the match that the cursor is at.
    fn selected(&self, rules: &Rules) -> Option<String> {
        if self.selection.is_none() {
            let hit = &self.search.as_ref()?.hits[self.current_hit()?];
            return Some(self.whole(hit.at, self.behind(hit)));
        }
        if self.rectangle {
            let (left, right, first, last) = self.block(rules)?;
            let rows: Vec<String> = (first..=last)
                .map(|line| self.part(line, left, right.min(self.len(line).max(left))))
                .collect();
            // As if the end of the last line was selected too, when the rectangle goes beyond it.
            let past = rules.vi && right > self.len(last);
            return Some(rows.join("\n") + if past { "\n" } else { "" });
        }
        let ((from, first), (to, last)) = self.range(rules)?;
        let mut out = String::new();
        for line in first..=last {
            let from = if line == first { from } else { 0 };
            let end = self.len(line);
            let to = if line == last { to.min(end) } else { end };
            out.push_str(&self.part(line, from, to.max(from)));
            if line != last && !self.is_wrapped(line) {
                out.push('\n');
            }
        }
        if rules.vi && to > self.len(last) && !self.is_wrapped(last) {
            out.push('\n');
        }
        Some(out)
    }

    fn select(&mut self, unit: Unit, start: Spot) {
        self.selection = Some(Selection {
            start,
            end: None,
            unit,
            above: false,
            flipped: false,
        });
    }

    fn clear(&mut self) {
        self.selection = None;
        self.rectangle = false;
    }

    /// Lay the text out for another size.
    pub fn fit(&mut self, w: usize, h: usize) {
        if (w, h) == (self.w, self.h) {
            return;
        }
        let line = self.line();
        if w != self.w {
            let mut lines = Vec::new();
            let mut places = Vec::with_capacity(self.lines.len());
            let mut at = 0;
            while at < self.lines.len() {
                let end = self.last_of(at);
                let mut glyphs = Vec::new();
                for line in at..=end {
                    places.push(lines.len() + glyphs.len() / w.max(1));
                    glyphs.extend(self.glyphs(line));
                }
                wrap(&glyphs, w, &mut lines);
                at = end + 1;
            }
            let new = places.get(line).copied().unwrap_or(0);
            if self.view {
                self.times.clear();
            }
            for (first, _) in &mut self.times {
                *first = places.get(*first).copied().unwrap_or(0);
            }
            self.lines = lines;
            (self.w, self.h) = (w, h);
            while self.lines.len() < h {
                self.lines.push(Line::new(&[], false));
            }
            // As much of the end as shows the line, or else the line first.
            let top = new.min(self.past());
            self.scroll = self.past() - top;
            self.y = new.min(self.last()) - top;
        } else {
            if h < self.h {
                // Rows that came with a larger size go away again, and the others stay.
                let rows = (self.h - h).min(self.added);
                self.added -= rows;
                self.lines.truncate(self.lines.len() - rows);
            } else {
                // First the lines above come back, and then there are empty ones.
                self.added += (h - self.h).saturating_sub(self.past());
            }
            self.h = h;
            while self.lines.len() < h {
                self.lines.push(Line::new(&[], false));
            }
            self.settle(line);
        }
        self.x = self.x.min(self.len(self.line()));
        self.selection = None;
        if let Some(search) = &self.search {
            let hits = self.find(&search.text, search.regular);
            if let Some(search) = &mut self.search {
                search.hits = hits;
            }
        }
    }

    fn settle(&mut self, line: usize) {
        let line = line.min(self.last());
        self.scroll = self.scroll.min(self.past());
        if line < self.top() {
            self.scroll = self.past() - line;
        }
        if line >= self.top() + self.h {
            self.scroll = self.past() + self.h - 1 - line;
        }
        self.y = line - self.top();
    }

    pub fn cursor(&self) -> (usize, usize) {
        (self.x.min(self.w - 1), self.y)
    }

    /// What the pane shows.
    pub fn picture(&self, server: &Server, context: &Context, rules: &Rules) -> Screen {
        let mut screen = Screen::new(self.w, self.h);
        let look = |name: &str| server.look(context, name);
        let (chosen, matched, current, marked) = (
            look("mode-style"),
            look("copy-mode-match-style"),
            look("copy-mode-current-match-style"),
            look("copy-mode-mark-style"),
        );
        let wear = |glyph: &mut Glyph, look: &Look| {
            glyph.look = Look {
                link: glyph.look.link,
                ..*look
            }
        };
        let top = self.top();
        for y in 0..self.h {
            screen.put(0, y, self.w, &self.glyphs(top + y));
        }
        if let Some((x, line)) = self
            .mark
            .filter(|&(_, line)| (top..top + self.h).contains(&line))
        {
            for (at, glyph) in screen.cells[(line - top) * self.w..(line - top + 1) * self.w]
                .iter_mut()
                .enumerate()
            {
                wear(glyph, &marked);
                if at == x {
                    std::mem::swap(&mut glyph.look.fg, &mut glyph.look.bg);
                }
            }
        }
        if let Some(search) = self.search.as_ref().filter(|search| search.shown) {
            let now = self.current_hit();
            for (number, hit) in search.hits.iter().enumerate() {
                let from = hit.at.1 * self.w + hit.at.0;
                for at in from..from + hit.len {
                    let Some(glyph) = at
                        .checked_sub(top * self.w)
                        .and_then(|at| screen.cells.get_mut(at))
                    else {
                        continue;
                    };
                    wear(
                        glyph,
                        if now == Some(number) {
                            &current
                        } else {
                            &matched
                        },
                    );
                }
            }
        }
        if self.rectangle {
            if let Some((left, right, first, last)) = self.block(rules) {
                for line in first.max(top)..=last.min(top + self.h - 1) {
                    let row = (line - top) * self.w;
                    for glyph in &mut screen.cells[row + left.min(self.w)..row + right.min(self.w)]
                    {
                        wear(glyph, &chosen);
                    }
                }
            }
        } else if let Some(((from, first), (to, last))) = self.range(rules) {
            let bottom = top + self.h - 1;
            let (from, first) = if first < top { (0, top) } else { (from, first) };
            let (to, last) = if last > bottom {
                (self.w - usize::from(!rules.vi), bottom)
            } else {
                (to, last)
            };
            for line in first..=last {
                let row = line.saturating_sub(top) * self.w;
                if line < top || line > bottom {
                    continue;
                }
                let from = if line == first { from.min(self.w) } else { 0 };
                // At the left edge it shows the character that it does not have.
                let to = if line == last {
                    to.clamp(usize::from(self.spot() == (to, last)), self.w)
                } else {
                    self.w
                };
                for glyph in &mut screen.cells[row + from..row + to.max(from)] {
                    wear(glyph, &chosen);
                }
            }
        }
        let glyphs: Vec<Glyph> = self
            .position(server)
            .chars()
            .map(|c| Glyph::new(c, chosen))
            .collect();
        screen.put(self.w.saturating_sub(glyphs.len()), 0, self.w, &glyphs);
        // At the end of a full row the cursor has no column of its own.
        if self.x >= self.w {
            if let Some(glyph) = screen.cells.get_mut((self.y + 1) * self.w - 1) {
                glyph.ch = '$';
                if self.y == 0 && !glyphs.is_empty() && !self.free() {
                    glyph.look = Look::default();
                }
            }
        }
        screen
    }

    /// What the corner says about the place in the history.
    pub fn position(&self, server: &Server) -> String {
        if self.hides || self.h == 1 || self.w == 1 {
            return String::new();
        }
        let mut text = String::new();
        if let Some(search) = self.search.as_ref().filter(|search| search.shown) {
            text = format!("({} results) ", search.hits.len());
        }
        let top = self.top();
        if top < self.past() {
            if let Some((_, time)) = self
                .times
                .iter()
                .rev()
                .find(|(first, _)| *first <= top)
                .or(self.times.first())
            {
                text += &format!("{} ", server.time(*time, "%H:%M:%S"));
            }
        }
        text + &format!("[{}/{}]", self.scroll, self.past())
    }

    pub fn variable(&self, name: &str, rules: &Rules) -> Option<String> {
        let flag = |on: bool| Some(if on { "1" } else { "0" }.to_owned());
        let ends = || self.ends(rules);
        let word = || {
            let spot = self.spot();
            if Self::class(self.at(spot), &rules.separators) != 2 {
                return String::new();
            }
            let ((from, first), (to, last)) = self.word_at(spot, &rules.separators);
            (first..=last)
                .map(|line| {
                    self.part(
                        line,
                        if line == first { from } else { 0 },
                        if line == last { to } else { self.w },
                    )
                })
                .collect()
        };
        Some(match name {
            "scroll_position" => self.scroll.to_string(),
            "rectangle_toggle" => return flag(self.rectangle),
            "copy_cursor_x" => self.x.to_string(),
            "copy_cursor_y" => self.y.to_string(),
            "copy_cursor_line" => self.part(self.line(), 0, self.len(self.line())),
            "copy_cursor_word" => word(),
            "copy_cursor_hyperlink" => return None,
            "selection_present" => return flag(ends().is_some_and(|(start, end)| start != end)),
            "selection_active" => {
                return flag(
                    self.selection
                        .is_some_and(|selection| selection.end.is_none()),
                )
            }
            "selection_start_x" => ends()?.0 .0.to_string(),
            "selection_start_y" => ends()?.0 .1.to_string(),
            "selection_end_x" => ends()?.1 .0.to_string(),
            "selection_end_y" => ends()?.1 .1.to_string(),
            "search_present" => {
                return flag(self.search.as_ref().is_some_and(|search| search.shown))
            }
            "search_count" => self
                .search
                .as_ref()
                .filter(|search| search.shown)?
                .hits
                .len()
                .to_string(),
            "search_count_partial" => return flag(false),
            "search_match" => {
                let hit = self.search.as_ref()?.hits.get(self.current_hit()?)?;
                self.part(hit.at.1, hit.at.0, hit.at.0 + hit.len)
            }
            _ => return None,
        })
    }

    /// The line at a row of the pane.
    pub fn shown(&self, y: usize) -> Vec<Glyph> {
        self.glyphs(self.top() + y)
    }

    pub fn show_mouse(&mut self, x: usize, y: usize) {
        self.y = y.min(self.h - 1);
        self.x = x;
    }

    fn at_bottom(&self) -> bool {
        self.scroll == 0 && self.y == self.h - 1
    }
}

/// Cut a line into rows.
fn wrap(glyphs: &[Glyph], w: usize, lines: &mut Vec<Line>) {
    let mut rest = glyphs;
    while rest.len() > w {
        let mut at = w;
        if w > 1 && rest[at].width == 0 {
            at -= 1;
        }
        lines.push(Line::new(&rest[..at], true));
        rest = &rest[at..];
    }
    lines.push(Line::new(rest, false));
}

fn apply_sgr(look: &mut Look, codes: &str) {
    use crate::cell::{self, Colour};
    let mut codes = codes
        .split(';')
        .map(|code| code.parse::<u16>().unwrap_or(0));
    while let Some(code) = codes.next() {
        match code {
            0 => *look = Look::default(),
            1 => look.attrs |= cell::BOLD,
            2 => look.attrs |= cell::DIM,
            3 => look.attrs |= cell::ITALICS,
            4 => look.attrs |= cell::UNDERSCORE,
            5 => look.attrs |= cell::BLINK,
            7 => look.attrs |= cell::REVERSE,
            8 => look.attrs |= cell::HIDDEN,
            9 => look.attrs |= cell::STRIKE,
            30..=37 => look.fg = Colour::Basic(code as u8 - 30),
            90..=97 => look.fg = Colour::Basic(code as u8 - 82),
            40..=47 => look.bg = Colour::Basic(code as u8 - 40),
            100..=107 => look.bg = Colour::Basic(code as u8 - 92),
            39 => look.fg = Colour::Default,
            49 => look.bg = Colour::Default,
            38 | 48 => {
                let colour = match codes.next() {
                    Some(5) => codes.next().map(|n| Colour::Indexed(n as u8)),
                    Some(2) => match (codes.next(), codes.next(), codes.next()) {
                        (Some(r), Some(g), Some(b)) => Some(Colour::Rgb(r as u8, g as u8, b as u8)),
                        _ => None,
                    },
                    _ => None,
                };
                if let Some(colour) = colour {
                    if code == 38 {
                        look.fg = colour;
                    } else {
                        look.bg = colour;
                    }
                }
            }
            _ => {}
        }
    }
}

/// The commands that end copy mode at the bottom, or after they copied.
fn plain_name(name: &str) -> (&str, bool, bool) {
    if let Some(name) = name.strip_suffix("-and-cancel") {
        return (name, true, false);
    }
    if let Some(name) = name.strip_suffix("-no-clear") {
        return (name, false, true);
    }
    (name, false, false)
}

impl Server {
    pub fn copy_rules(&self, place: Place) -> Rules {
        Rules {
            vi: self.text(place, "mode-keys") == "vi",
            separators: self.text(place, "word-separators").to_owned(),
            wraps: self.flag(place, "wrap-search"),
        }
    }

    /// Put a pane in copy mode, or show another part if it is.
    pub fn copy_mode(
        &mut self,
        id: u32,
        source: Option<u32>,
        options: &[(char, bool)],
        mouse: Option<Event>,
    ) {
        let has = |flag: char| options.contains(&(flag, true));
        let Some(pane) = self.panes.get(&id) else {
            return;
        };
        let (w, h) = pane.size();
        let there = matches!(pane.mode(), Some(crate::mode::Mode::Copy(copy)) if !copy.view);
        if has('q') {
            return self.leave_modes(id);
        }
        if !there {
            let Some(from) = self.panes.get(&source.unwrap_or(id)) else {
                return;
            };
            let mut copy = Copy::new(from, w, h);
            if source.is_some() {
                (copy.x, copy.y, copy.scroll) = (0, 0, copy.past());
            }
            copy.leaves = has('e');
            copy.hides = has('H');
            if let Some(pane) = self.panes.get_mut(&id) {
                copy.jump = None;
                if let Some((text, up)) = pane.search.clone() {
                    copy.search = Some(Search {
                        text,
                        regular: true,
                        up,
                        hits: Vec::new(),
                        shown: false,
                        passed: false,
                    });
                }
                pane.modes.push(crate::mode::Mode::Copy(Box::new(copy)));
            }
            self.mode_changed(id);
        }
        if let Some(copy) = self.copy_of(id) {
            if has('u') {
                copy.page(false, false);
            }
            if has('d') {
                copy.page(true, false);
                if copy.leaves && copy.scroll == 0 {
                    return self.leave_modes(id);
                }
            }
        }
        if has('M') {
            if let Some(event) = mouse {
                self.begin_drag(id, &event);
            }
        }
        self.redraw_pane(id);
    }

    pub fn copy_of(&mut self, id: u32) -> Option<&mut Copy> {
        match self.panes.get_mut(&id)?.modes.last_mut()? {
            crate::mode::Mode::Copy(copy) => Some(copy),
            _ => None,
        }
    }

    fn begin_drag(&mut self, id: u32, event: &Event) {
        let Some(pane) = self.panes.get(&id) else {
            return;
        };
        // It begins where the mouse was before. If that is another pane, the next move is the first one here.
        let before = self
            .clients
            .get(&event.client)
            .and_then(|client| client.clicks.from)
            .unwrap_or(*event);
        let (Some((x, y)), (now_x, now_y)) = (before.in_pane(pane), event.near_pane(pane)) else {
            return;
        };
        let Some(copy) = self.copy_of(id) else { return };
        copy.show_mouse(x, y);
        let start = copy.spot();
        copy.select(Unit::Char, (x, start.1));
        copy.show_mouse(now_x, now_y);
        if let Some(client) = self.clients.get_mut(&event.client) {
            client.clicks.drag = Some(Drag::Select(id));
        }
        self.drag_selection(id, event);
    }

    /// The mouse moved with its button down.
    pub fn drag_selection(&mut self, id: u32, event: &Event) {
        let Some(pane) = self.panes.get(&id) else {
            return;
        };
        let place = event.in_pane(pane);
        // At the first and the last row the text moves for as long as the mouse stays there.
        let edge = place
            .map(|(_, y)| y)
            .filter(|&y| y == 0 || y + 1 == pane.size().1)
            .map(|y| y == 0);
        if let (Some((x, y)), Some(copy)) = (place, self.copy_of(id)) {
            copy.show_mouse(x, y);
        }
        let number = self.counted();
        if let Some(client) = self.clients.get_mut(&event.client) {
            let waits = std::mem::replace(&mut client.clicks.edge, edge.map(|up| (up, number)));
            match (waits, edge) {
                (Some((_, old)), Some(up)) => client.clicks.edge = Some((up, old)),
                (None, Some(_)) => self.scroll_selection(event.client, number),
                _ => {}
            }
        }
        self.redraw_pane(id);
    }

    /// The mouse still is at an edge.
    pub fn scroll_selection(&mut self, client: u32, number: u64) {
        let Some(clicks) = self.clients.get(&client).map(|client| &client.clicks) else {
            return;
        };
        let (Some((up, known)), Some(Drag::Select(id))) = (clicks.edge, clicks.drag) else {
            return;
        };
        let Some(copy) = self.copy_of(id) else { return };
        if known != number || copy.scroll == if up { copy.past() } else { 0 } {
            if let Some(client) = self.clients.get_mut(&client).filter(|_| known == number) {
                client.clicks.edge = None;
            }
            return;
        }
        if up {
            copy.y = 0;
            copy.up(false);
        } else {
            copy.y = copy.h - 1;
            copy.down(false);
        }
        self.redraw_pane(id);
        self.after(STEP, crate::queue::Timer::Scroll(client, number));
    }

    /// Run a command of copy mode, for `send-keys -X`.
    pub fn copy_command(
        &mut self,
        id: u32,
        words: &[String],
        count: usize,
        state: &State,
    ) -> Result<(), String> {
        let place = self.place_of_pane(id);
        let place = Place {
            session: state.current.session,
            ..place
        };
        let rules = self.copy_rules(place);
        let Some((name, args)) = words.split_first() else {
            return Ok(());
        };
        let Some(pane) = self.panes.get(&id) else {
            return Ok(());
        };
        let source = match pane.mode() {
            Some(crate::mode::Mode::Copy(copy)) => copy.source,
            _ => return Err("not in a mode".to_owned()),
        };
        let session = state.current.session;
        if name == "refresh-from-pane" {
            let Some(mut pane) = self.panes.remove(&source) else {
                return Ok(());
            };
            let mut modes = std::mem::take(&mut pane.modes);
            let copy = if source == id {
                modes.last_mut()
            } else {
                self.panes
                    .get_mut(&id)
                    .and_then(|pane| pane.modes.last_mut())
            };
            if let Some(crate::mode::Mode::Copy(copy)) = copy {
                if !copy.view {
                    copy.refresh(&pane);
                }
            }
            pane.modes = modes;
            self.panes.insert(source, pane);
            self.redraw_pane(id);
            return Ok(());
        }
        let (short, leaves, keeps) = plain_name(name);
        // With more words than it takes a command does nothing.
        let most = match short {
            _ if short.starts_with("copy-pipe") => 2,
            _ if short.starts_with("copy-")
                || short.starts_with("pipe")
                || matches!(
                    short,
                    "goto-line"
                        | "jump-forward"
                        | "jump-backward"
                        | "jump-to-forward"
                        | "jump-to-backward"
                ) =>
            {
                1
            }
            _ if short.starts_with("search-forward") || short.starts_with("search-backward") => 1,
            _ => 0,
        };
        if args.len() > most {
            return Ok(());
        }
        let what = short
            .strip_prefix("copy-")
            .or_else(|| short.strip_prefix("pipe").map(|_| "pipe"));
        let what = what.filter(|what| {
            matches!(
                *what,
                "selection" | "end-of-line" | "line" | "pipe" | "pipe-end-of-line" | "pipe-line"
            )
        });
        if let Some(what) = what {
            // What goes into a buffer, and what a command gets.
            let copies = short.starts_with("copy-");
            let pipes = what.starts_with("pipe");
            let (command, prefix) = if pipes {
                (args.first(), args.get(1))
            } else {
                (None, args.first())
            };
            let Some(copy) = self.copy_of(id) else {
                return Ok(());
            };
            let part = if what.ends_with("end-of-line") {
                let start = copy.spot();
                let end = copy.last_of((start.1 + count.saturating_sub(1)).min(copy.last()));
                copy.whole(start, (copy.len(end), end)) + if rules.vi { "\n" } else { "" }
            } else if what.ends_with("line") {
                let first = copy.first_of(copy.line());
                let last = copy.last_of((copy.line() + count.saturating_sub(1)).min(copy.last()));
                copy.whole((0, first), (copy.len(last), last)) + if rules.vi { "\n" } else { "" }
            } else {
                copy.selected(&rules).unwrap_or_default()
            };
            if !keeps {
                copy.clear();
            }
            if leaves {
                self.leave_mode(id);
            }
            self.redraw_pane(id);
            if part.is_empty() {
                return Ok(());
            }
            let data = text::to_bytes(&part);
            if pipes {
                let own = self.text(place, "copy-command").to_owned();
                let command = command
                    .cloned()
                    .filter(|command| !command.is_empty())
                    .unwrap_or(own);
                if !command.is_empty() {
                    if let Ok(job) = self.start_job(
                        &command,
                        session,
                        None,
                        (true, false),
                        crate::jobs::For::Nothing,
                    ) {
                        self.feed_job(job, &data);
                    }
                }
            }
            if copies {
                if self.text(place, "set-clipboard") != "off" {
                    self.give_clipboard(id, &data, b"");
                }
                self.add_buffer_named(prefix.map(String::as_str), data);
                if let Some(target) = self.target_with(id) {
                    self.notify("pane-set-clipboard", target);
                }
            }
            return Ok(());
        }
        if short == "append-selection" {
            let Some(copy) = self.copy_of(id) else {
                return Ok(());
            };
            let part = copy.selected(&rules).unwrap_or_default();
            copy.clear();
            if leaves {
                self.leave_mode(id);
            }
            if !part.is_empty() {
                self.append_buffer(None, text::to_bytes(&part));
            }
            self.redraw_pane(id);
            return Ok(());
        }
        let mouse = state.mouse.filter(|_| state.key.is_some_and(Key::is_mouse));
        if let ("begin-selection", Some(event)) = (&name[..], mouse) {
            self.begin_drag(id, &event);
            return Ok(());
        }
        if name.starts_with("select-") {
            if let (Some(event), Some(pane)) = (mouse, self.panes.get(&id)) {
                let (x, y) = event.near_pane(pane);
                if let Some(copy) = self.copy_of(id) {
                    copy.show_mouse(x, y);
                }
            }
        }
        let Some(copy) = self.copy_of(id) else {
            return Ok(());
        };
        let then = copy.act(name, args, count, &rules);
        let search = copy
            .search
            .as_ref()
            .map(|search| (search.text.clone(), search.up));
        if let (Some(pane), true) = (self.panes.get_mut(&id), name.starts_with("search")) {
            pane.search = search;
        }
        if matches!(then, Then::Leave) {
            self.leave_mode(id);
        }
        self.redraw_pane(id);
        Ok(())
    }
}

impl Copy {
    fn whole(&self, (from, first): Spot, (to, last): Spot) -> String {
        let mut out = String::new();
        for line in first..=last {
            out.push_str(&self.part(
                line,
                if line == first { from } else { 0 },
                if line == last { to } else { self.len(line) },
            ));
            if line != last && !self.is_wrapped(line) {
                out.push('\n');
            }
        }
        out
    }

    fn refresh(&mut self, pane: &Pane) {
        let line = self.line();
        self.take(pane);
        self.scroll = self.scroll.min(self.past());
        self.settle(line);
        self.x = self.x.min(self.len(self.line()));
    }

    fn act(&mut self, name: &str, args: &[String], count: usize, rules: &Rules) -> Then {
        let first = args.first().map(String::as_str).unwrap_or_default();
        let (short, leaves, _) = plain_name(name);
        let left_bottom = |copy: &Self| copy.leaves || leaves;
        let to_char = first.chars().next();
        match short {
            "cancel" => return Then::Leave,
            "begin-selection" => {
                let spot = self.spot();
                self.select(Unit::Char, spot);
            }
            "clear-selection" => self.clear(),
            "stop-selection" => {
                if let Some((_, end)) = self.ends(rules) {
                    if let Some(selection) = &mut self.selection {
                        selection.end.get_or_insert(end);
                    }
                }
            }
            "other-end" => {
                for _ in 0..count.max(1) % 2 {
                    let spot = self.spot();
                    let Some(mut selection) = self.selection else {
                        break;
                    };
                    let end = selection.end.unwrap_or(spot);
                    let start = selection.start;
                    if let (Unit::Line(from, to), None) = (selection.unit, selection.end) {
                        // The line of the cursor stays selected, and the cursor goes to the far side of the other one.
                        let (first, last) = (self.first_of(end.1), self.last_of(end.1));
                        selection.unit = Unit::Line((0, first), (self.len(last), last));
                        selection.start = (0, first);
                        selection.above = end.1 >= from.1;
                        self.selection = Some(selection);
                        self.go(if end.1 < from.1 { to } else { from });
                        continue;
                    }
                    let (start, end) = match selection.unit {
                        Unit::Char => (start, end),
                        _ => self.ends(rules).unwrap_or((start, end)),
                    };
                    selection.unit = Unit::Char;
                    // One that no longer follows the cursor does so again, and the cursor goes to its end first.
                    let stopped = selection.end.take().is_some();
                    if !stopped {
                        selection.start = end;
                        selection.flipped = !selection.flipped;
                    }
                    self.selection = Some(selection);
                    self.go(if stopped { end } else { start });
                }
            }
            "rectangle-toggle" => {
                return self.act(
                    if self.rectangle {
                        "rectangle-off"
                    } else {
                        "rectangle-on"
                    },
                    args,
                    count,
                    rules,
                )
            }
            "rectangle-on" => {
                self.rectangle = true;
                self.x = self.x.min(self.len(self.line()));
            }
            "rectangle-off" => {
                self.rectangle = false;
                self.x = self.x.min(self.len(self.line()));
            }
            "toggle-position" => self.hides = !self.hides,
            "set-mark" => self.mark = Some(self.spot()),
            "jump-to-mark" => {
                let (x, line) = self.mark.unwrap_or(self.entry);
                let line = line.min(self.last());
                self.mark = Some(self.spot());
                let top = line.min(self.past());
                (self.scroll, self.x, self.y) = (self.past() - top, x, line - top);
            }
            "cursor-up" => {
                for _ in 0..count {
                    self.up(false);
                }
            }
            "cursor-down" => {
                for _ in 0..count {
                    self.down(false);
                    if leaves && self.at_bottom() {
                        return Then::Leave;
                    }
                }
            }
            "cursor-left" => {
                for _ in 0..count {
                    self.left();
                }
            }
            "cursor-right" => {
                for _ in 0..count {
                    self.right();
                }
            }
            "scroll-up" => {
                for _ in 0..count {
                    self.up(true);
                }
            }
            "scroll-down" => {
                for _ in 0..count {
                    self.down(true);
                }
                if left_bottom(self) && self.scroll == 0 {
                    return Then::Leave;
                }
            }
            "page-up" => {
                for _ in 0..count {
                    self.page(false, false);
                }
            }
            "halfpage-up" => {
                for _ in 0..count {
                    self.page(false, true);
                }
            }
            "page-down" | "halfpage-down" => {
                for _ in 0..count {
                    self.page(true, short == "halfpage-down");
                    if left_bottom(self) && self.scroll == 0 {
                        return Then::Leave;
                    }
                }
            }
            "scroll-middle" | "scroll-top" | "scroll-bottom" => {
                let line = self.line();
                let row = match short {
                    "scroll-middle" => (self.h - 1) / 2,
                    "scroll-top" => 0,
                    _ => self.h - 1,
                };
                let top = line.saturating_sub(row).min(self.past());
                self.scroll = self.past() - top;
                self.y = line - top;
            }
            "top-line" => (self.x, self.y) = (0, 0),
            "middle-line" => (self.x, self.y) = (0, (self.h - 1) / 2),
            "bottom-line" => (self.x, self.y) = (0, self.h - 1),
            "history-top" => (self.x, self.y, self.scroll) = (0, 0, self.past()),
            "history-bottom" => {
                (self.y, self.scroll) = (self.h - 1, 0);
                self.x = self.len(self.line());
            }
            "goto-line" => {
                if let Ok(line) = first.parse::<usize>() {
                    self.scroll = line.min(self.past());
                }
            }
            "start-of-line" => {
                let line = self.first_of(self.line());
                self.go((0, line));
            }
            // In a rectangle that is the edge of the screen.
            "end-of-line" if self.free() => self.x = self.w,
            "end-of-line" => {
                let line = self.last_of(self.line());
                let x = self.len(line);
                self.go((x, line));
            }
            "back-to-indentation" => {
                let line = self.first_of(self.line());
                let x = self
                    .glyphs(line)
                    .iter()
                    .position(|glyph| glyph.ch != ' ')
                    .unwrap_or(0);
                self.go((x, line));
            }
            "next-word" => {
                for _ in 0..count {
                    self.next_word(&rules.separators);
                }
            }
            "next-space" => {
                for _ in 0..count {
                    self.next_word("");
                }
            }
            "next-word-end" => {
                for _ in 0..count {
                    self.next_word_end(rules, &rules.separators);
                }
            }
            "next-space-end" => {
                for _ in 0..count {
                    self.next_word_end(rules, "");
                }
            }
            "previous-word" => {
                for _ in 0..count {
                    self.previous_word(&rules.separators);
                }
            }
            "previous-space" => {
                for _ in 0..count {
                    self.previous_word("");
                }
            }
            "next-paragraph" => {
                for _ in 0..count {
                    self.paragraph(true);
                }
            }
            "previous-paragraph" => {
                for _ in 0..count {
                    self.paragraph(false);
                }
            }
            "next-matching-bracket" => {
                for _ in 0..count {
                    self.bracket(false, rules);
                }
            }
            "previous-matching-bracket" => {
                for _ in 0..count {
                    self.bracket(true, rules);
                }
            }
            "jump-forward" | "jump-backward" | "jump-to-forward" | "jump-to-backward" => {
                if let Some(to) = to_char {
                    let jump = Jump {
                        to,
                        up: short.ends_with("backward"),
                        before: short.starts_with("jump-to"),
                    };
                    self.jump = Some(jump);
                    for _ in 0..count {
                        self.jump(jump);
                    }
                }
            }
            "jump-again" | "jump-reverse" => {
                if let Some(jump) = self.jump {
                    let jump = Jump {
                        up: jump.up != (short == "jump-reverse"),
                        ..jump
                    };
                    for _ in 0..count {
                        self.jump(jump);
                    }
                }
            }
            "select-word" => {
                let (from, to) = self.word_at(self.spot(), &rules.separators);
                let to = if rules.vi {
                    (to.0.saturating_sub(1), to.1)
                } else {
                    to
                };
                self.select(Unit::Word(from, to), from);
                self.go(to);
            }
            "select-line" => {
                let (from, to) = (
                    self.first_of(self.line()),
                    self.last_of((self.line() + count.saturating_sub(1)).min(self.last())),
                );
                self.select(Unit::Line((0, from), (self.len(to), to)), (0, from));
                self.go((self.len(to), to));
            }
            "search-forward"
            | "search-backward"
            | "search-forward-text"
            | "search-backward-text" => {
                if !first.is_empty() {
                    self.search = Some(Search {
                        text: first.to_owned(),
                        regular: !short.ends_with("-text"),
                        up: short.contains("backward"),
                        hits: Vec::new(),
                        shown: false,
                        passed: false,
                    });
                }
                for turn in 0..count {
                    let up = short.contains("backward");
                    self.search(up, rules, turn > 0);
                }
            }
            "search-again" | "search-reverse" => {
                let up = self.search.as_ref().is_some_and(|search| search.up)
                    != (short == "search-reverse");
                for _ in 0..count {
                    self.search(up, rules, true);
                }
            }
            "search-forward-incremental" | "search-backward-incremental" => {
                let mut signs = first.chars();
                let Some(sign) = signs.next() else {
                    return Then::Stay;
                };
                let text = signs.as_str();
                let up = short.contains("backward");
                let same = self
                    .search
                    .as_ref()
                    .is_some_and(|search| search.text == text);
                if sign == '=' {
                    // The text changed, so it is looked for from the place where the search began.
                    let (spot, scroll) = *self.began.get_or_insert((self.spot(), self.scroll));
                    self.scroll = scroll.min(self.past());
                    self.go(spot);
                }
                if text.is_empty() {
                    self.search = None;
                    return Then::Stay;
                }
                let up = match sign {
                    '+' => false,
                    '-' => true,
                    _ => up,
                };
                if let Some(search) = &mut self.search {
                    search.up = up;
                }
                if !same || sign == '=' {
                    self.search = Some(Search {
                        text: text.to_owned(),
                        regular: false,
                        up,
                        hits: Vec::new(),
                        shown: false,
                        passed: false,
                    });
                }
                self.search(up, rules, same && sign != '=');
            }
            _ => {}
        }
        if !name.contains("incremental") && !matches!(name, "search-again" | "search-reverse") {
            self.began = None;
        }
        // Most commands take the marks of a search away, but with vi keys those that only move do not.
        let moves = matches!(
            short,
            "other-end"
                | "goto-line"
                | "top-line"
                | "middle-line"
                | "bottom-line"
                | "scroll-up"
                | "scroll-down"
                | "start-of-line"
                | "end-of-line"
        ) || ["cursor-", "history-", "jump-", "next-", "previous-"]
            .iter()
            .any(|start| short.starts_with(start))
            || short.contains("page");
        let goes = matches!(
            short,
            "jump-to-mark" | "next-matching-bracket" | "previous-matching-bracket"
        );
        if short != "toggle-position"
            && !short.starts_with("search")
            && (goes || !moves || !rules.vi)
        {
            if let Some(search) = &mut self.search {
                search.shown = false;
            }
        }
        Then::Stay
    }
}
