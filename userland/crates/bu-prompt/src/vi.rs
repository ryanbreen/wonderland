//! The commands of vi mode.
use crate::{
    complete::Kind,
    editor::{Alert, Ask, Change, Done, Editor, Fine, Host, Pending, Step, MOST_COUNT},
    expansion,
    functions::Function::{self, *},
    history::History,
    keymap::Mode,
    keys::ESCAPE,
    text::Words,
};
use bu_locale::Class;

/// What a motion after it changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Delete,
    Change,
    Yank,
}

#[derive(Clone, Copy, Debug)]
pub struct Operator {
    act: Act,
    start: usize,
    /// The count before the operator, which the one of the motion multiplies.
    times: i64,
}

/// A command that needs one more character.
#[derive(Clone, Copy, Debug)]
pub enum Wait {
    /// `f`, `F`, `t`, and `T`.
    Find(u8),
    Replace,
    SetMark,
    GotoMark,
}

/// The last change, for `.`.
#[derive(Clone, Debug, Default)]
struct Repeat {
    function: Option<Function>,
    key: u8,
    count: Option<i64>,
    motion: Option<(Function, u8, Option<i64>)>,
    /// The character of `r` or the motion.
    text: Vec<u8>,
    inserted: Option<Vec<u8>>,
}

#[derive(Default)]
pub struct Vi {
    pub operator: Option<Operator>,
    /// The last search for a character.
    found: Option<(u8, Vec<u8>)>,
    marks: [Option<usize>; 26],
    repeat: Repeat,
    /// The change that runs now.
    typed: Repeat,
    /// Where a change that inserts began, while it goes on.
    inserts: Option<usize>,
    /// The end and the text of what was typed in one place without a command.
    typed_here: (usize, Vec<u8>),
    /// How many characters replace mode wrote over.
    pub replaced: usize,
    /// Whether `.` runs a change now.
    repeating: bool,
    /// Whether the cursor stays after the last character this time.
    pub stays: bool,
}

impl Vi {
    pub fn start(&mut self) {
        self.keep_typed();
        self.operator = None;
        self.inserts = None;
        self.replaced = 0;
        self.marks = [None; 26];
    }

    /// Note text that the user types at a place.
    pub fn note_typed(&mut self, place: usize, text: &[u8]) {
        if self.inserts.is_none() {
            if self.typed_here.0 != place {
                self.typed_here.1.clear();
            }
            self.typed_here.0 = place + text.len();
            self.typed_here.1.extend(text);
        }
    }

    /// Let `.` repeat what was typed before the first command.
    fn keep_typed(&mut self) {
        let (_, text) = std::mem::take(&mut self.typed_here);
        if !text.is_empty() {
            self.repeat = Repeat {
                function: Some(ViInsertionMode),
                key: b'i',
                inserted: Some(text),
                ..Repeat::default()
            };
        }
    }
}

/// Whether a character belongs to a word for `vi-unix-word-rubout`. A control character does.
fn joins(c: char) -> bool {
    Words::Plain.has(c) || c.is_control() && !matches!(c, '\t' | '\n')
}

/// How a character takes part in words.
fn class(c: char, big: bool) -> u8 {
    match c {
        ' ' | '\t' | '\n' => 0,
        _ if big || c == '_' || Class::Alnum.matches(c) => 1,
        _ => 2,
    }
}

impl Editor {
    fn class_at(&self, at: usize, big: bool) -> Option<u8> {
        self.char_at(at).map(|c| class(c, big))
    }

    fn next_word(&mut self, big: bool) -> bool {
        let Some(own) = self.class_at(self.point, big) else {
            return false;
        };
        let end = self.line.len();
        for inside in [Some(own).filter(|own| *own != 0), Some(0)] {
            while inside.is_some() && self.point < end {
                if self.class_at(self.point, big) != inside {
                    break;
                }
                self.point += self.after(self.point);
            }
        }
        true
    }

    fn word_end(&mut self, big: bool) -> bool {
        let next = self.point + self.after(self.point);
        if next >= self.line.len() {
            return false;
        }
        self.point = next;
        while self.class_at(self.point, big) == Some(0) {
            self.point += self.after(self.point);
        }
        if self.point >= self.line.len() {
            self.settle();
            return true;
        }
        let own = self.class_at(self.point, big);
        loop {
            let next = self.point + self.after(self.point);
            if next >= self.line.len() || self.class_at(next, big) != own {
                return true;
            }
            self.point = next;
        }
    }

    fn word_start(&mut self, big: bool) -> bool {
        if self.point == 0 {
            return false;
        }
        let mut own = None;
        while self.point > 0 {
            let start = self.point - self.before(self.point);
            let class = self.class_at(start, big);
            if own.is_none() && class != Some(0) {
                own = class;
            }
            if own.is_some() && class != own {
                break;
            }
            self.point = start;
        }
        true
    }

    /// Go to where `vi-unix-word-rubout` stops: the start of a run of letters
    /// and digits, or the end of the last one before what comes between.
    fn before_word(&mut self) {
        let blank = |c| matches!(c, ' ' | '\t' | '\n');
        let mut other = false;
        if self.char_before().is_some_and(blank) {
            while self.char_before().is_some_and(blank) {
                self.point -= self.before(self.point);
            }
            // After blanks, it looks from the last character on.
            other = !self.char_before().is_some_and(joins);
            self.point -= self.before(self.point);
        }
        other |= !self.char_before().is_some_and(joins);
        while self.char_before().is_some_and(|c| joins(c) != other)
        {
            self.point -= self.before(self.point);
        }
    }

    fn char_before(&self) -> Option<char> {
        let len = self.before(self.point);
        (len > 0).then(|| self.char_at(self.point - len)).flatten()
    }

    /// Which way a command moves, with `big` for the words between blanks.
    fn repeat_motion(&mut self, go: fn(&mut Self, bool) -> bool, big: bool) -> Done {
        let start = self.point;
        for _ in 0..self.times().max(0) {
            if !go(self, big) {
                // Going part of the way is enough.
                return if self.point == start { Alert } else { Fine };
            }
        }
        Fine
    }

    /// Go to insert mode as one change, with what has changed before.
    fn begin_insert(&mut self) {
        self.mode = Mode::Insert;
        self.vi.inserts = Some(self.point);
        self.vi.replaced = 0;
    }

    pub(crate) fn vi_append(&mut self) {
        self.point += self.after(self.point);
        self.remember(Change::Begin);
        self.begin_insert();
    }

    fn movement(&mut self) -> Done {
        if let Some(start) = self.vi.inserts.take() {
            let text = self.line.get(start.min(self.point)..self.point);
            self.vi.repeat.inserted = Some(text.unwrap_or_default().to_vec());
            self.remember(Change::End);
        } else if self.mode == Mode::Insert {
            // `u` takes back only what came after this.
            self.changes.clear();
            self.vi.keep_typed();
        }
        self.overwrites = false;
        if self.mode == Mode::Insert && self.point > 0 {
            self.point -= self.before(self.point);
        }
        self.mode = Mode::Command;
        Fine
    }

    fn begin_change(&mut self, function: Function, key: u8) {
        self.vi.typed = Repeat {
            function: Some(function),
            key,
            count: self.count,
            ..Repeat::default()
        };
    }

    /// The change is complete, so `.` can repeat it.
    fn end_change(&mut self) {
        self.vi.repeat = std::mem::take(&mut self.vi.typed);
    }

    /// Keep the motion of an operator, so `.` can repeat it.
    pub(crate) fn note_motion(&mut self, function: Function, key: u8) {
        if let Some(operator) = self.vi.operator.filter(|_| self.typed) {
            self.count = Some(self.times().saturating_mul(operator.times).min(MOST_COUNT));
        }
        self.vi.typed.motion = Some((function, key, self.count));
    }

    /// Whether this can come after an operator.
    pub(crate) fn takes(operator: Operator, motion: Function) -> bool {
        match motion {
            ViDeleteTo => operator.act == Act::Delete,
            ViChangeTo => operator.act == Act::Change,
            ViYankTo => operator.act == Act::Yank,
            _ => matches!(
                motion,
                BackwardChar
                    | ForwardChar
                    | BeginningOfLine
                    | EndOfLine
                    | ForwardWord
                    | BackwardWord
                    | ViNextWord
                    | ViPrevWord
                    | ViEndWord
                    | ViCharSearch
                    | ViColumn
                    | ViFirstPrint
                    | ViBackToIndent
                    | ViMatch
                    | ViGotoMark
                    | ViArgDigit
            ),
        }
    }

    /// A command that has its motion.
    pub(crate) fn operate(&mut self, operator: Operator, motion: Function, moved: bool) -> Done {
        let start = operator.start;
        let end = std::mem::replace(&mut self.point, start);
        let search = motion == ViCharSearch;
        // At the start of the line there is nothing before it.
        let first = matches!(motion, BeginningOfLine | ViFirstPrint);
        let moved = moved && !(first && start == end && operator.act != Act::Change);
        if !moved && !first && motion != ViGotoMark && (start == end || search) {
            self.ring();
        }
        // `t` and the character that is next. A change takes that one.
        let next = moved && start == end && search;
        if next && operator.act != Act::Change {
            self.end_change();
            return Alert;
        }
        if !moved && start == end {
            if operator.act == Act::Change {
                // The change goes on with nothing deleted.
                self.remember(Change::Begin);
                self.begin_insert();
                self.end_change();
                return Fine;
            }
            return Alert;
        }
        let whole = matches!(motion, ViDeleteTo | ViChangeTo | ViYankTo);
        let mut range = start.min(end)..start.max(end);
        if whole {
            range = 0..self.line.len();
        }
        let included = matches!(motion, ViEndWord | ViCharSearch | ViMatch)
            && (end > start || moved && start == end);
        // A search that found too few ends before the last one that it found.
        let included = included && (moved || !search);
        if included {
            range.end += self.after(range.end);
        }
        let place = range.start;
        let text = self.line[range.clone()].to_vec();
        if operator.act == Act::Change {
            self.remember(Change::Begin);
        }
        if operator.act == Act::Yank {
            self.point = start;
        } else {
            self.delete(range);
            self.point = place;
        }
        self.save_kill(text, true);
        self.kills_now = false;
        if operator.act == Act::Change {
            self.begin_insert();
        }
        if operator.act != Act::Yank {
            self.end_change();
        }
        Fine
    }

    fn begin_operator(&mut self, function: Function, key: u8, act: Act) -> Done {
        if !self.vi.repeating {
            self.begin_change(function, key);
        }
        let mut operator = Operator {
            act,
            start: self.point,
            times: 1,
        };
        if key.is_ascii_uppercase() {
            self.point = self.line.len();
            return self.operate(operator, EndOfLine, true);
        }
        // The digits of the motion are a number of their own.
        if std::mem::take(&mut self.typed) {
            operator.times = self.times();
        }
        self.vi.operator = Some(operator);
        if !self.vi.repeating {
            // Without a motion that fits, `.` does nothing.
            self.vi.repeat = self.vi.typed.clone();
        }
        Fine
    }

    fn find_character(&mut self, key: u8, text: &[u8]) -> Done {
        let back = key.is_ascii_uppercase();
        // With a count that is too large, this is the last one.
        if !matches!(self.find(text, back), Fine) {
            return Alert;
        }
        match key {
            b't' => self.point -= self.before(self.point),
            b'T' => self.point += self.after(self.point),
            _ => {}
        }
        Fine
    }

    /// The character that a command waited for.
    pub(crate) fn vi_character(&mut self, wait: Wait, text: &[u8]) -> Done {
        let operator = self.vi.operator.take();
        if text == [ESCAPE] && !self.vi.repeating {
            // It can begin the sequence of another key.
            self.push_back(text);
        }
        let mark = text.first().map(|b| usize::from(b.wrapping_sub(b'a')));
        let mark = mark.filter(|&mark| mark < 26);
        let cancelled = text == [ESCAPE];
        let (function, done) = match wait {
            _ if cancelled => (Abort, Fine),
            Wait::Find(key) => {
                self.vi.found = Some((key, text.to_vec()));
                self.vi.typed.text = text.to_vec();
                (ViCharSearch, self.find_character(key, text))
            }
            Wait::Replace => {
                self.vi.typed.text = text.to_vec();
                if self.line.is_empty() {
                    self.end_change();
                }
                (ViChangeChar, self.replace_characters(text))
            }
            Wait::SetMark => {
                if let Some(mark) = mark {
                    self.vi.marks[mark] = Some(self.point);
                }
                (ViSetMark, if mark.is_some() { Fine } else { Alert })
            }
            Wait::GotoMark => match mark.and_then(|mark| self.vi.marks[mark]) {
                Some(place) => {
                    let done = if place == self.point && operator.is_some() {
                        Alert
                    } else {
                        Fine
                    };
                    self.point = place.min(self.line.len());
                    (ViGotoMark, done)
                }
                None => (ViGotoMark, Alert),
            },
        };
        let done = match operator {
            Some(_) if cancelled => Fine,
            Some(operator) => self.operate(operator, function, matches!(done, Fine)),
            None => done,
        };
        self.finish(function);
        done
    }

    fn replace_characters(&mut self, text: &[u8]) -> Done {
        if self.point >= self.line.len() {
            return Alert;
        }
        self.remember(Change::Begin);
        let mut last = self.point;
        // Near the end of the line, there may be fewer than it asks for.
        for _ in 0..self.times().max(1) {
            let step = self.after(self.point);
            if step == 0 {
                break;
            }
            last = self.point;
            self.delete(last..last + step);
            self.insert_text(text);
        }
        self.remember(Change::End);
        self.point = last;
        self.end_change();
        Fine
    }

    fn change_case(&mut self) -> Done {
        self.remember(Change::Begin);
        for _ in 0..self.times().max(0) {
            let Some(c) = self.char_at(self.point) else {
                break;
            };
            let end = self.point + self.after(self.point);
            if end == self.line.len() && !c.is_alphabetic() {
                // It cannot go on, and there is nothing to change.
                self.ring();
                continue;
            }
            let own = self.line[self.point..end].to_vec();
            let text = crate::text::changed_case(c, &own, !Class::Upper.matches(c));
            self.delete(self.point..end);
            self.insert_text(&text);
        }
        self.remember(Change::End);
        self.end_change();
        Fine
    }

    fn match_bracket(&mut self) -> Done {
        const PAIRS: [(u8, u8); 3] = [(b'(', b')'), (b'[', b']'), (b'{', b'}')];
        let bracket = |b: u8| {
            let open = PAIRS
                .iter()
                .find(|pair| pair.0 == b)
                .map(|pair| (*pair, true));
            open.or_else(|| {
                PAIRS
                    .iter()
                    .find(|pair| pair.1 == b)
                    .map(|pair| (*pair, false))
            })
        };
        let rest = &self.line[self.point..];
        let Some(at) = rest.iter().position(|&b| bracket(b).is_some()) else {
            return Alert;
        };
        let at = self.point + at;
        let Some(((open, close), forward)) = bracket(self.line[at]) else {
            return Alert;
        };
        let mut depth = 0;
        let mut check = |i: usize| {
            let b = self.line[i];
            depth += i32::from(b == open) - i32::from(b == close);
            depth == 0
        };
        let found = if forward {
            (at..self.line.len()).find(|&i| check(i))
        } else {
            (0..=at).rev().find(|&i| check(i))
        };
        match found {
            Some(place) => self.move_to(place),
            None => Alert,
        }
    }

    /// Do the last change again.
    fn redo(&mut self, history: &mut History, host: &mut dyn Host) -> Done {
        let mut repeat = self.vi.repeat.clone();
        let Some(function) = repeat.function else {
            // Before any change, this is like typing nothing.
            self.remember(Change::Begin);
            self.begin_insert();
            return Fine;
        };
        let given = self.count;
        let count = given.or(repeat.count);
        repeat.count = count;
        self.count = count;
        self.vi.typed = repeat.clone();
        self.vi.repeating = true;
        let mut done = self.run(function, &[repeat.key], history, host);
        if let (Some(operator), Some((motion, key, count))) =
            (self.vi.operator.take(), repeat.motion)
        {
            self.count = given.or(count);
            let moved = if motion == ViCharSearch && !matches!(key, b';' | b',') {
                self.find_character(key, &repeat.text)
            } else {
                self.run_motion(motion, key, operator, history, host)
            };
            done = self.operate(operator, motion, matches!(moved, Fine));
        }
        if let Pending::Vi(Wait::Replace) = std::mem::take(&mut self.pending) {
            done = self.replace_characters(&repeat.text);
        }
        // `_` again is a new start, without what was typed after it.
        let inserted = repeat.inserted.as_ref();
        let inserted = inserted.filter(|_| function != ViYankArg);
        if let (Some(text), Mode::Insert) = (inserted, self.mode) {
            if self.overwrites {
                let end = (self.point + text.len()).min(self.line.len());
                self.delete(self.point..end);
            }
            let inserts = matches!(
                function,
                ViInsertionMode
                    | ViAppendMode
                    | ViAppendEol
                    | ViInsertBeg
                    | ViOverstrike
                    | ViReplace
            );
            let times = given.filter(|_| inserts).unwrap_or(1).clamp(1, 1 << 16);
            self.insert_text(&text.repeat(times as usize));
            let place = self.point;
            self.movement();
            if matches!(function, ViChangeTo | ViSubst) {
                self.point = place;
                self.settle();
            }
        }
        self.vi.repeating = false;
        self.vi.repeat = repeat;
        done
    }

    fn run_motion(
        &mut self,
        motion: Function,
        key: u8,
        operator: Operator,
        history: &mut History,
        host: &mut dyn Host,
    ) -> Done {
        self.vi.operator = Some(operator);
        let done = self.run(motion, &[key], history, host);
        self.vi.operator = None;
        done
    }

    /// The commands that only vi mode has.
    #[allow(clippy::too_many_lines)]
    pub(crate) fn vi_command(
        &mut self,
        function: Function,
        key: u8,
        history: &mut History,
        host: &mut dyn Host,
    ) -> Done {
        let big = key.is_ascii_uppercase();
        let changes = self.vi.operator.is_some_and(|own| own.act == Act::Change);
        match function {
            ViArgDigit => self.digit(key, false),
            ViMovementMode => self.movement(),
            ViInsertionMode => {
                self.begin_change(function, key);
                self.end_change();
                self.remember(Change::Begin);
                self.begin_insert();
                Fine
            }
            ViAppendMode | ViAppendEol | ViInsertBeg => {
                self.begin_change(function, key);
                self.end_change();
                match function {
                    ViAppendEol => self.point = self.line.len(),
                    ViInsertBeg => self.point = 0,
                    _ => self.point += self.after(self.point),
                }
                self.remember(Change::Begin);
                self.begin_insert();
                Fine
            }
            ViReplace | ViOverstrike => {
                self.begin_change(function, key);
                self.end_change();
                self.remember(Change::Begin);
                self.begin_insert();
                self.overwrites = true;
                Fine
            }
            ViOverstrikeDelete => {
                if self.undo_one() {
                    Fine
                } else {
                    Alert
                }
            }
            ViEofMaybe if self.line.is_empty() => Ask(Step::End),
            ViEofMaybe => self.accept(history),

            // Motions.
            ViNextWord if changes && self.class_at(self.point, big) != Some(0) => {
                // `cw` leaves the blanks after the word.
                let next = self.point + self.after(self.point);
                let own = self.class_at(self.point, big);
                let mut count = self.times();
                if next >= self.line.len() || self.class_at(next, big) != own {
                    count -= 1;
                }
                while count > 0 && self.word_end(big) {
                    count -= 1;
                }
                self.point += self.after(self.point);
                Fine
            }
            // From the last character there is no next word.
            ViNextWord
                if self.point + self.after(self.point) >= self.line.len()
                    && self.vi.operator.is_none() =>
            {
                Alert
            }
            ViNextWord => self.repeat_motion(Self::next_word, big),
            ViForwardWord | ViFword => self.repeat_motion(Self::next_word, false),
            ViForwardBigword | ViFWord => self.repeat_motion(Self::next_word, true),
            ViPrevWord => self.repeat_motion(Self::word_start, big),
            ViBackwardWord | ViBword => self.repeat_motion(Self::word_start, false),
            ViBackwardBigword | ViBWord => self.repeat_motion(Self::word_start, true),
            ViEndWord => {
                // At the end of the line, that is where the word ends.
                self.repeat_motion(Self::word_end, big);
                Fine
            }
            ViEword => self.repeat_motion(Self::word_end, false),
            ViEndBigword | ViEWord => self.repeat_motion(Self::word_end, true),
            ViFirstPrint | ViBackToIndent => {
                let blanks = self.line.iter().take_while(|b| b" \t".contains(b)).count();
                self.move_to(blanks)
            }
            ViColumn => {
                let columns = self.times().max(1) - 1;
                self.point = 0;
                self.advance(columns);
                Fine
            }
            ViMatch => self.match_bracket(),
            ViCharSearch => match key {
                b';' | b',' => {
                    let Some((own, text)) = self.vi.found.clone() else {
                        // Without an operator, that is no mistake.
                        return if self.vi.operator.is_none() {
                            Fine
                        } else {
                            Alert
                        };
                    };
                    let own = if key == b';' { own } else { own ^ 0x20 };
                    self.find_character(own, &text)
                }
                _ => {
                    self.pending = Pending::Vi(Wait::Find(key));
                    Fine
                }
            },
            ViSetMark => {
                self.pending = Pending::Vi(Wait::SetMark);
                Fine
            }
            ViGotoMark => {
                self.pending = Pending::Vi(Wait::GotoMark);
                Fine
            }

            // Changes.
            ViDeleteTo | ViChangeTo | ViYankTo => {
                let act = match function {
                    ViDeleteTo => Act::Delete,
                    ViChangeTo => Act::Change,
                    _ => Act::Yank,
                };
                if self.vi.operator.is_some() {
                    return Fine;
                }
                self.begin_operator(function, key, act)
            }
            ViDelete | ViRubout => {
                self.begin_change(function, key);
                self.end_change();
                if self.line.is_empty() {
                    return Alert;
                }
                let count = self.times().max(1);
                let start = self.point;
                self.advance(if function == ViDelete { count } else { -count });
                let range = start.min(self.point)..start.max(self.point);
                if range.is_empty() {
                    return Alert;
                }
                let place = range.start;
                let text = self.delete(range);
                self.point = place;
                self.after_kill = false;
                self.save_kill(text, true);
                self.kills_now = false;
                Fine
            }
            ViSubst => {
                self.begin_change(function, key);
                self.end_change();
                let start = self.point;
                let range = if big {
                    0..self.line.len()
                } else {
                    self.advance(self.times().max(1));
                    start..self.point
                };
                self.remember(Change::Begin);
                self.point = range.start;
                let text = self.delete(range);
                self.save_kill(text, true);
                self.kills_now = false;
                self.begin_insert();
                Fine
            }
            ViChangeChar => {
                self.begin_change(function, key);
                self.pending = Pending::Vi(Wait::Replace);
                Fine
            }
            ViChangeCase => {
                self.begin_change(function, key);
                self.change_case()
            }
            ViPut => {
                self.begin_change(function, key);
                self.end_change();
                if !big {
                    self.point += self.after(self.point);
                }
                let Some(text) = self.kills.get(self.kill).cloned() else {
                    // The cursor has made room for it.
                    self.vi.stays = true;
                    return Alert;
                };
                self.put(&text.repeat(self.times().clamp(1, 1 << 10) as usize));
                if self.point > 0 {
                    self.point -= self.before(self.point);
                }
                Fine
            }
            ViYankPop => self.run(YankPop, &[key], history, host),
            ViRedo => self.redo(history, host),
            ViUnixWordRubout => {
                if self.point == 0 {
                    return Alert;
                }
                let times = self.times().clamp(1, 1 << 10);
                self.kill_moved(|editor| {
                    (0..times).for_each(|_| editor.before_word());
                    Fine
                })
            }
            ViYankArg => {
                self.begin_change(function, key);
                self.end_change();
                let place = self.place.checked_sub(1);
                let words = place.and_then(|place| history.text(place));
                let words = words
                    .map(|line| expansion::words(line, history.comment))
                    .unwrap_or_default();
                let index = match self.count {
                    Some(count) => usize::try_from(count).ok().and_then(|n| n.checked_sub(1)),
                    None => words.len().checked_sub(1),
                };
                let Some(word) = index.and_then(|i| words.get(i)) else {
                    return Alert;
                };
                self.vi_append();
                self.insert_text(b" ");
                self.insert_text(word);
                Fine
            }
            ViTildeExpand => {
                self.run(TildeExpand, &[key], history, host);
                self.remember(Change::Begin);
                self.begin_insert();
                Fine
            }

            // The history.
            ViFetchHistory => {
                let place = self.place;
                let done = self.run(FetchHistory, &[key], history, host);
                if place == self.place {
                    return Alert;
                }
                done
            }
            ViSearch => self.begin_plain(key != b'?', key),
            ViSearchAgain => {
                let done = self.search_again(!big, history);
                // Once more when there was something to look for.
                if matches!(done, Alert) && !self.plain.is_empty() {
                    self.ring();
                }
                done
            }
            ViComplete => {
                // The whole word counts, wherever the cursor is in it.
                let rest = &self.line[self.point..];
                let blank = rest.iter().position(|b| b" \t\n".contains(b));
                self.point += blank.unwrap_or(rest.len());
                if self.line[..self.point].trim_ascii().is_empty() {
                    // There is no word yet, and that is the only match.
                    return match key {
                        b'=' => Ask(Step::Show(b"\n".to_vec())),
                        _ => {
                            self.insert_text(if key == b'*' { b" " } else { b"/" });
                            self.end_vi_completion(Complete);
                            Fine
                        }
                    };
                }
                let how = match key {
                    b'*' => InsertCompletions,
                    b'=' => PossibleCompletions,
                    _ => Complete,
                };
                let done = self.complete(how, Kind::Paths, host);
                if !matches!(self.pending, Pending::Matches(_)) {
                    self.end_vi_completion(how);
                }
                done
            }
            _ => Alert,
        }
    }

    pub(crate) fn end_vi_completion(&mut self, how: Function) {
        if how == PossibleCompletions {
            self.settle();
        } else {
            self.remember(Change::Begin);
            self.begin_insert();
        }
    }
}
