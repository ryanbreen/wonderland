//! Operators, selections, and putting text back. Vim's reference manual describes them in
//! motion.txt (operators and the shape of a motion), change.txt, and visual.txt.
use crate::edit::{Result, Text, Visual, MAX_COUNT};
use crate::insert::Edge;
use crate::motion::{blank, first, next, prev, Keys, Pos, Shape};
use crate::select::Select;
use bu_bytes::{ByteSlice, Unit};
use bu_lines::{
    pattern::{Area, Place},
    RegisterShape,
};
use bu_screen::Key;

const NOTHING: &str = "Nothing in the register";

pub(crate) const TOO_LONG: &str = "Too much text";
/// The most bytes that one command puts in.
pub(crate) const MOST_TEXT: usize = 1 << 30;

/// A selection that has ended, which gv makes again.
#[derive(Clone, Copy)]
pub struct Selection {
    anchor: Pos,
    pos: Pos,
    pub(crate) shape: Shape,
    goal: Option<usize>,
    /// The columns that the marks < and > got.
    columns: [usize; 2],
    /// How far the cursor and the start were past their places.
    beyond: [Option<usize>; 2],
}

impl Selection {
    /// The places of the marks < and >, and how far each is past its place.
    pub(crate) fn past_marks(&self) -> [(Pos, usize); 2] {
        let [pos, anchor] = self.beyond.map(Option::unwrap_or_default);
        let (pos, anchor) = ((self.pos, pos), (self.anchor, anchor));
        match self.anchor <= self.pos {
            true => [anchor, pos],
            false => [pos, anchor],
        }
    }
}

/// The last selection before and after a text was put over it, each with the revision of the
/// file that it belongs to.
#[derive(Clone, Copy)]
pub(crate) struct Replaced {
    file: usize,
    sides: [(u64, Option<Selection>); 2],
}

/// How large a selection was, for a repeat at another place.
#[derive(Clone, Copy)]
pub struct Size {
    shape: Shape,
    /// The lines after the first.
    rows: usize,
    /// Characters on the last line, or the display columns of a block.
    width: usize,
    /// Whether it goes up to the ends of its lines.
    to_end: bool,
}

/// The columns of a block, on the screen.
#[derive(Clone, Copy)]
pub(crate) struct Block {
    pub(crate) top: usize,
    pub(crate) bottom: usize,
    pub(crate) left: usize,
    pub(crate) right: usize,
}

/// The part of a line that a block takes: bytes, and how many cells of a character that
/// lies across an edge are outside the block on each side.
struct Part {
    start: usize,
    end: usize,
    before: usize,
    after: usize,
    /// The cells inside the block, up to where the line ends.
    cells: usize,
}

fn plural(count: usize) -> &'static str {
    if count == 1 {
        ""
    } else {
        "s"
    }
}

fn case(c: char, op: u8) -> char {
    let one = |mut mapped: std::char::ToUppercase| match (mapped.next(), mapped.next()) {
        (Some(up), None) => up,
        _ => c,
    };
    let upper = one(c.to_uppercase());
    let mut mapped = c.to_lowercase();
    let lower = match (mapped.next(), mapped.next()) {
        (Some(low), None) => low,
        _ => c,
    };
    match op {
        b'u' => lower,
        b'U' => upper,
        b'?' => match c {
            'a'..='m' | 'A'..='M' => char::from(c as u8 + 13),
            'n'..='z' | 'N'..='Z' => char::from(c as u8 - 13),
            _ => c,
        },
        _ if lower != c => lower,
        _ => upper,
    }
}

/// Text with the case of its letters changed as an operator says.
fn cased(text: &[u8], op: u8) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    let mut utf8 = [0; 4];
    for unit in text.units() {
        match unit {
            Unit::Scalar(c) => out.extend_from_slice(case(c, op).encode_utf8(&mut utf8).as_bytes()),
            Unit::Invalid(b) => out.push(b),
        }
    }
    out
}

impl Visual {
    /// Go to a motion's destination, or let an operator act on the text up to it.
    /// `numbered` is set for the motions that fill register 1 even within a line.
    pub fn apply(
        &mut self,
        op: Option<u8>,
        dest: Pos,
        mut shape: Shape,
        numbered: bool,
    ) -> Result<()> {
        let force = self.force.take();
        let exact = std::mem::take(&mut self.exact);
        let Some(op) = op else {
            self.moved = true;
            self.pos = dest;
            self.sized = None;
            if self.leaves_end() && self.anchor.is_some() && shape == Shape::Inclusive {
                // The character that the motion ends on is selected too, if it went forward.
                if self.anchor.is_some_and(|(anchor, _)| dest > anchor) {
                    self.pos.col = next(self.line(dest.row), dest.col);
                    self.passed = true;
                }
            }
            return Ok(());
        };
        if op != b'y' {
            self.changeable()?;
        }
        let to_end = self.goal == Some(usize::MAX);
        // Without startofline the column is the same after whole lines go or move.
        if matches!(op, b'<' | b'>') || shape == Shape::Lines && op == b'd' {
            self.goal = self.goal.filter(|_| !self.editor.flag("startofline"));
            self.landing(self.pos.row);
        } else {
            self.goal = None;
        }
        let (mut from, mut to) = (self.pos.min(dest), self.pos.max(dest));
        match force {
            // Measured: a motion that goes nowhere makes no block.
            Some(Shape::Block) if from == to && shape == Shape::Exclusive && op != b'y' => {
                return Ok(())
            }
            Some(Shape::Block) => {
                let block = self.block_between(self.pos, dest, false);
                return self.operate_block(op, block, 1);
            }
            Some(Shape::Lines) => shape = Shape::Lines,
            Some(_) => {
                shape = match shape {
                    Shape::Exclusive => Shape::Inclusive,
                    _ => Shape::Exclusive,
                }
            }
            None => (),
        }
        // Vim's help, fold-behavior: a closed fold at an end goes with all of its lines. This is
        // the one place where an operator takes them, and what follows gets plain lines. Where
        // the text ends in the first column it does not take the fold.
        if shape == Shape::Lines {
            if let Some((row, _)) = self.editor.closed_fold(from.row) {
                from = Pos::new(row, 0);
            }
            to.row = self.editor.fold_end(to.row);
        } else if self.editor.has_folds() && (from < to || shape == Shape::Inclusive) {
            if let Some((row, _)) = self.editor.closed_fold(from.row) {
                from = Pos::new(row, 0);
            }
            if to.col > 0 || shape == Shape::Inclusive {
                if let Some((_, row)) = self.editor.closed_fold(to.row) {
                    to = Pos::new(row, self.line(row).len());
                }
            }
        }
        if shape == Shape::Inclusive {
            to.col = next(self.line(to.row), to.col);
        }
        if shape != Shape::Lines {
            // Measured: a motion that ends with the line takes its last character.
            let ends = from.row == to.row && from < to && to.col == self.line(to.row).len();
            self.including = shape == Shape::Inclusive || ends;
        }
        if exact
            && to.col == 0
            && to.row > from.row
            && (from.row..to.row).all(|row| self.line(row).is_empty())
        {
            // Backspace went over whole lines.
            to = Pos::new(to.row - 1, 0);
            shape = Shape::Lines;
        }
        if shape == Shape::Exclusive && !exact && to.col == 0 && to.row > from.row {
            // Vim's help, exclusive: a motion that ends in the first column takes the end of
            // the line before it, and whole lines if it starts before any text.
            to = Pos::new(to.row - 1, self.line(to.row - 1).len());
            if from.col <= first(self.line(from.row)) {
                shape = Shape::Lines;
            }
        }
        if op == b'c' && to_end && shape == Shape::Inclusive && from == to {
            // Measured: c$ at an empty line empties the register, and other motions there
            // leave it alone.
            self.store(vec![Text::default()], RegisterShape::Chars, op, false)?;
        }
        let whole = shape == Shape::Lines || force.is_some();
        if op == b'd' && !whole && to.row > from.row {
            // Vim's help, d-special: a deletion that leaves only blanks takes the lines.
            let before = &self.line(from.row)[..from.col];
            let after = &self.line(to.row)[to.col..];
            if before.iter().chain(after).all(blank) {
                shape = Shape::Lines;
            }
        }
        self.operate(op, from, to, shape == Shape::Lines, numbered)
    }

    /// Let the expression of formatexpr format some lines. Returns whether it leaves that to vi,
    /// which it cannot where it changed them.
    fn format_asked(&mut self, from: usize, to: usize) -> Result<bool> {
        let lines = |vi: &Self| [from, to].map(|row| vi.editor.buffer.line_id(row));
        let before = (self.editor.number(), self.editor.buffer.len(), lines(self));
        self.pos = Pos::new(from, first(self.line(from)));
        self.editor.buffer.span_lines(from, to);
        let mut left = false;
        self.run_unseen(|editor| {
            left = editor.format_asked(from, to + 1 - from, &mut std::io::sink())?;
            Ok(())
        })?;
        Ok(left && before == (self.editor.number(), self.editor.buffer.len(), lines(self)))
    }
    /// The operator g@: the function of operatorfunc gets the text between the marks [ and ].
    fn operate_asked(&mut self, from: Pos, to: Pos, kind: &str) -> Result<()> {
        let last = match kind {
            // A selection goes up to the first column of the next line where it has the end of one.
            "char" if to.col == 0 && to.row > from.row => {
                let line = self.line(to.row - 1);
                Pos::new(to.row - 1, line.len().saturating_sub(1))
            }
            "char" if to.col > 0 => Pos::new(to.row, prev(self.line(to.row), to.col)),
            // Measured: the end of a line is past what a mark can say.
            "line" if to.col >= self.line(to.row).len() => Pos::new(to.row, 0),
            _ => to,
        };
        self.pos = from;
        // Measured: it also works in an empty buffer.
        if self.editor.buffer.len() > 0 {
            self.editor.buffer.mark(b'[', from.row, from.col)?;
            self.editor.buffer.mark(b']', last.row, last.col)?;
        }
        // The dot repeats this, and not what the function types.
        let keys = self.keys.clone();
        let result = self.run_unseen(|editor| editor.operate_asked(kind, &mut std::io::sink()));
        self.keys.clone_from(&keys);
        self.keep_keys();
        self.keys = keys;
        result
    }

    /// Vim types the command line for the operator !, which can still be changed.
    fn ask_filter(&mut self, range: &str) {
        self.filtering = true;
        self.prompt.insert(range.as_bytes());
        self.asking = Some(b':');
    }

    /// Act on the text from one place up to another, or on their lines.
    pub fn operate(
        &mut self,
        op: u8,
        from: Pos,
        to: Pos,
        lines: bool,
        numbered: bool,
    ) -> Result<()> {
        let rows = to.row - from.row + 1;
        match op {
            b'!' => {
                // An address that counts would count from the end of a closed fold.
                let last = to.row;
                let range = if self.editor.fold_end(from.row) >= last {
                    ".!".to_owned()
                } else if last == self.end() {
                    ".,$!".to_owned()
                } else if [from.row, last]
                    .iter()
                    .any(|&r| self.editor.closed_fold(r).is_some())
                {
                    format!(".,{last}!")
                } else {
                    format!(".,.+{}!", rows - 1)
                };
                self.pos = from;
                self.ask_filter(&range);
                return Ok(());
            }
            b'<' | b'>' => return self.shift(from, to.row, op == b'>', 1),
            b'=' => {
                let text = first(self.line(from.row));
                let col = match from.row == to.row {
                    true => from.col.min(text),
                    false => from.col,
                };
                self.set_place(Pos::new(from.row, col));
                return self.reindent(from.row, to.row);
            }
            b'f' => {
                self.pos = from;
                self.locate();
                // Measured: dot repeats no fold command, also where that changes markers.
                self.keys.clear();
                return self.editor.make_fold((from.row, to.row));
            }
            b'q' if self.editor.asks("formatexpr") && !self.format_asked(from.row, to.row)? => {
                return Ok(());
            }
            b'@' => return self.operate_asked(from, to, if lines { "line" } else { "char" }),
            b'q' if !self.editor.value("formatprg").is_empty() => {
                let program = self.editor.value("formatprg").to_vec();
                let rows = self.end() - to.row;
                self.send_lines(&program, from.row, to.row)?;
                // Measured: the cursor is at the last line of what came back.
                self.pos.row = (self.end() - rows).max(1);
                self.pos.col = first(self.line(self.pos.row));
                return Ok(());
            }
            b'q' | b'w' => return self.format(from.row, to.row, op == b'w'),
            b'u' | b'U' | b'~' | b'?' => {
                let (a, b) = if lines {
                    (
                        Pos::new(from.row, 0),
                        Pos::new(to.row, self.line(to.row).len()),
                    )
                } else {
                    (from, to)
                };
                self.pos = from;
                self.set_place(from);
                self.change_case(a, b, op)?;
                self.span(a, b);
                if rows > self.editor.num("report") {
                    self.tell(format!("{rows} line{} changed", plural(rows)));
                }
                return Ok(());
            }
            _ => (),
        }
        if op == b'd' && !lines && from == to {
            // Nothing is deleted, and the registers keep what they have.
            self.pos = from;
            self.editor.buffer.touch(from.row);
            return Ok(());
        }
        if op == b'd' && self.editor.buffer.is_empty() {
            return Ok(());
        }
        let text = self.text(from, to, lines);
        let shape = if lines {
            RegisterShape::Lines
        } else {
            RegisterShape::Chars
        };
        let large = rows > 1 || lines || numbered;
        // Measured: a change of nothing leaves the registers alone too.
        if op != b'c' || lines || from != to {
            self.store(text, shape, op, large)?;
        }
        if op == b'y' {
            self.pos = from;
            if lines || rows > 1 {
                self.report_copied(rows, "");
            }
            match lines {
                true => self.editor.buffer.span_lines(from.row, to.row),
                false => self.span(from, to),
            }
            return Ok(());
        }
        self.set_place(from);
        self.pos = from;
        if !lines {
            if from == to {
                self.editor.buffer.touch(from.row);
            }
            self.span(from, from);
            self.erase(from, to)?;
        } else if op == b'c' {
            let mut indent = self.line(from.row).to_vec();
            indent.truncate(indent.iter().take_while(|b| blank(b)).count());
            if !self.editor.flag("autoindent") {
                indent.clear();
            }
            self.pos.col = indent.len();
            self.insertion.indented = !indent.is_empty();
            let count = if self.editor.buffer.is_empty() {
                0
            } else {
                rows
            };
            if count > 1 {
                // Measured: undoing it goes to the second of the lines.
                self.editor.buffer.return_to(from.row + 1, from.col);
            }
            // Measured: a text without lines gets one when something is typed.
            if count > 0 {
                let line = vec![indent.into()];
                self.editor.buffer.edit(from.row - 1, count, line)?;
            }
        } else {
            self.editor.buffer.edit(from.row - 1, rows, vec![])?;
            self.pos.row = from.row.min(self.end());
            self.pos.col = self.landing(self.pos.row);
            self.landed = true;
        }
        if op == b'c' {
            self.begin(1, false);
            if lines && (self.indents_code() || self.indents_own() || self.indents_lisp()) {
                self.indent_typed()?;
            }
            // Measured: the line says that text is typed now, and not how many lines are gone.
            if self.editor.flag("showmode") {
                return Ok(());
            }
        }
        self.report(rows - usize::from(!lines), "deleted");
        Ok(())
    }

    pub(crate) fn report(&mut self, rows: usize, what: &str) {
        if what == "deleted" && self.editor.buffer.is_empty() {
            self.say("--No lines in buffer--");
        } else if rows > self.editor.num("report") {
            self.say(match what {
                "deleted" if rows == 1 => "1 line less".to_owned(),
                "deleted" => format!("{rows} fewer lines"),
                _ if rows == 1 => format!("1 line {what}"),
                _ => format!("{rows} lines {what}"),
            });
        }
    }

    /// Say how much was copied, and into which register if one was named.
    fn report_copied(&mut self, rows: usize, of: &str) {
        if rows > self.editor.num("report") && self.register != Some(b'_') {
            let lines = if rows == 1 { "line" } else { "lines" };
            let register = self.register.map(char::from);
            let into = register.map(|name| format!(" into \"{name}"));
            let into = into.unwrap_or_default();
            self.tell(format!("{of}{rows} {lines} yanked{into}"));
        }
    }

    /// Set the marks [ and ] to the first and the last character up to a place.
    pub(crate) fn span(&mut self, from: Pos, to: Pos) {
        let last = prev(self.line(to.row), to.col.min(self.line(to.row).len()));
        let to = (to.row, last).max((from.row, from.col));
        self.editor.buffer.span((from.row, from.col), to);
    }

    /// Undoing the change that follows returns the cursor here.
    pub(crate) fn set_place(&mut self, p: Pos) {
        self.editor.buffer.place(p.row, p.col);
    }

    fn text(&self, from: Pos, to: Pos, lines: bool) -> Vec<Text> {
        (from.row..=to.row)
            .map(|row| {
                let line = self.line(row);
                let lo = if !lines && row == from.row {
                    from.col
                } else {
                    0
                };
                let hi = if !lines && row == to.row {
                    to.col
                } else {
                    line.len()
                };
                Text::from(&line[lo..hi])
            })
            .collect()
    }

    /// Put what an operator took in the registers that it fills.
    fn store(&mut self, text: Vec<Text>, shape: RegisterShape, op: u8, large: bool) -> Result<()> {
        let register = match self.register {
            Some(b'"') | None => None,
            Some(r) if r.is_ascii_alphanumeric() || matches!(r, b'-' | b'_') => Some(r),
            Some(_) => return Err("This register cannot be written"),
        };
        let deleted = (op != b'y').then_some(large);
        let kind = (self.including, std::mem::take(&mut self.choosing));
        if !self.editor.awaits("TextYankPost") {
            self.editor.buffer.store(register, text, shape, deleted);
            return Ok(());
        }
        (self.editor.given.1, self.editor.given.2) = (register, vec![op]);
        let name = register.unwrap_or(b'"');
        self.editor
            .buffer
            .store(register, text.clone(), shape, deleted);
        // What goes to the end of a register is told with all of it.
        let (text, shape) = match self.editor.buffer.register(name) {
            Some((text, shape)) if name.is_ascii_uppercase() => (text.to_vec(), shape),
            _ => (text, shape),
        };
        self.editor.tell_yank(op, register, (&text, shape), kind);
        Ok(())
    }

    /// Change the case of the letters from one place up to another.
    pub fn change_case(&mut self, from: Pos, to: Pos, op: u8) -> Result<()> {
        let mut changed = Vec::new();
        let mut same = true;
        if from.row < to.row {
            // U takes back only what was done in one line.
            (self.watched, self.original) = (None, None);
        }
        for row in from.row..=to.row {
            let line = self.line(row);
            let lo = if row == from.row { from.col } else { 0 };
            let hi = if row == to.row { to.col } else { line.len() };
            let new = [&line[..lo], &cased(&line[lo..hi], op), &line[hi..]].concat();
            same &= new == line;
            changed.push(Text::from(new));
        }
        if !same {
            self.editor
                .buffer
                .edit(from.row - 1, changed.len(), changed)?;
        } else {
            // Measured: an undo that changes nothing takes this back.
            self.editor.buffer.touch_lines(from.row, to.row);
        }
        Ok(())
    }

    fn shift(&mut self, from: Pos, last: usize, right: bool, times: usize) -> Result<()> {
        if self.editor.buffer.is_empty() {
            return Ok(());
        }
        self.set_place(from);
        let text = first(self.line(from.row));
        if let Some(saved) = &mut self.watched {
            saved.2 = saved.2.min(text);
        }
        for _ in 0..times.min(MAX_COUNT) {
            self.editor.shift(from.row, last, right)?;
        }
        self.pos = Pos::new(from.row, self.landing(from.row));
        // Measured: the text shows where the cursor is.
        self.editor.update_folds();
        self.editor.show_line(from.row);
        self.changed = Some(Pos::new(from.row, 0));
        let rows = last - from.row + 1;
        self.report_shift(rows, if right { '>' } else { '<' }, times);
        Ok(())
    }

    fn report_shift(&mut self, rows: usize, sign: char, times: usize) {
        if rows > self.editor.num("report") {
            let (s, each) = (plural(rows), plural(times));
            self.tell(format!("{rows} line{s} {sign}ed {times} time{each}"));
        }
    }

    /// Join lines, with a space between the text of two unless `plain` is set.
    pub(crate) fn join(&mut self, from: usize, to: usize, plain: bool) -> Result<()> {
        let wanted = to - from;
        let to = to.min(self.end());
        if to <= from {
            if wanted > 1 {
                self.pos.col = 0;
                return Ok(());
            }
            return Err("No more lines");
        }
        let (joined, col) = self.editor.joined(from, to, plain);
        let first = self.editor.joined(from, from + 1, plain).1;
        let end = joined.len();
        let rows = to - from + 1;
        self.editor
            .buffer
            .edit(from - 1, rows, vec![joined.into()])?;
        self.editor.buffer.span((from, first), (from, end));
        self.pos = Pos::new(from, col);
        // Measured: the last change is that the lines after it went.
        self.changed = Some(Pos::new(from + 1, 0));
        Ok(())
    }

    /// r replaces characters with one that is typed next.
    /// gr writes over the columns that a character takes, as gR does.
    pub(crate) fn replace_cells(&mut self, character: &[u8]) -> Result<()> {
        let (_, count) = self.take_count()?;
        let from = self.pos;
        if from.col >= self.line(from.row).len() {
            return Err("End of line");
        }
        for _ in 0..count.max(1) {
            let p = self.pos;
            let (end, blanks) = self.under_cells(character);
            self.erase(p, Pos::new(p.row, end))?;
            self.insert(&[character, &b" ".repeat(blanks)].concat())?;
            self.pos.col -= blanks;
        }
        self.span(from, self.pos);
        self.pos.col = prev(self.line(self.pos.row), self.pos.col);
        self.unsay();
        Ok(())
    }

    pub(crate) fn replace_characters(&mut self, character: &[u8], entered: bool) -> Result<()> {
        if self.anchor.is_some() {
            return self.replace_selection(character, entered);
        }
        let (_, count) = self.take_count()?;
        let n = count.max(1);
        let mut end = self.pos;
        let line = self.line(end.row);
        for _ in 0..n {
            if end.col >= line.len() {
                return Err("End of line");
            }
            end.col = next(line, end.col);
        }
        let from = self.pos;
        let kept = self.editor.buffer.kept_properties(from.row);
        self.erase(from, end)?;
        if entered {
            self.editor.show_line(from.row);
            self.insert(&[b"\n", self.indent_of(from.row).as_slice()].concat())?;
        } else {
            self.insert(&character.repeat(n))?;
            let sizes = [from.col, end.col - from.col, character.len() * n];
            self.editor.buffer.overwrite(from.row, kept, sizes);
            self.span(from, self.pos);
            self.pos.col = prev(self.line(self.pos.row), self.pos.col);
            // Each character is a change of its own.
            self.entry = Some(self.pos);
        }
        Ok(())
    }

    pub(crate) fn erase(&mut self, a: Pos, b: Pos) -> Result<()> {
        if self.editor.buffer.is_empty() || a == b {
            self.pos = a;
            return Ok(());
        }
        let line = [&self.line(a.row)[..a.col], &self.line(b.row)[b.col..]].concat();
        self.editor.buffer.work_near(a.row, a.col);
        self.editor
            .buffer
            .edit(a.row - 1, b.row - a.row + 1, vec![line.into()])?;
        self.pos = a;
        self.changed = Some(a);
        self.enter_change(a);
        Ok(())
    }

    /// What a register holds, with those that Vim fills itself.
    pub(crate) fn contents(&self, name: u8) -> Result<(Vec<Text>, RegisterShape)> {
        let one = |text: &[u8]| (vec![Text::from(text)], RegisterShape::Chars);
        let found = match name {
            b'/' => one(self.editor.last_pattern()),
            b':' => one(self.editor.last_command()),
            b'%' => one(self.editor.current_name()),
            b'#' => one(self.editor.alternate_name()),
            b'.' => (
                self.insertion
                    .last
                    .split(|&b| b == b'\n')
                    .map(Text::from)
                    .collect(),
                RegisterShape::Chars,
            ),
            _ => {
                let (text, shape) = self.editor.buffer.register(name).ok_or(NOTHING)?;
                (text.to_vec(), shape)
            }
        };
        let empty = found.0.len() < 2 && found.0.iter().all(|line| line.is_empty());
        if found.1 == RegisterShape::Chars && empty {
            return Err(NOTHING);
        }
        Ok(found)
    }

    pub(crate) fn put(&mut self, after: bool, n: usize, follow: bool) -> Result<()> {
        let name = self.register.unwrap_or(b'"');
        let given = self.editor.buffer.register(name);
        if given.is_some_and(|(data, _)| data.iter().all(|line| line.is_empty()) && data.len() < 2)
            && given.is_some_and(|(_, shape)| shape == RegisterShape::Chars)
        {
            // Measured: a register whose text is empty is no mistake, and dot repeats it.
            self.keep_keys();
            return Ok(());
        }
        let (data, shape) = self
            .contents(name)
            .map_err(|error| self.editor.blame(&[name], error))
            .inspect_err(|_| {
                self.editor.buffer.touch(self.pos.row);
                // Measured: dot repeats it, as it does one that puts something.
                self.keep_keys();
            })?;
        self.put_text(&data, shape, after, n, follow)
    }

    fn put_text(
        &mut self,
        data: &[Text],
        shape: RegisterShape,
        after: bool,
        n: usize,
        follow: bool,
    ) -> Result<()> {
        let size: usize = data.iter().map(|line| line.len() + 1).sum();
        if size.saturating_mul(n) > MOST_TEXT {
            return Err(TOO_LONG);
        }
        match shape {
            RegisterShape::Chars => {
                if after {
                    self.pos.col = next(self.line(self.pos.row), self.pos.col);
                }
                let start = self.pos;
                self.insert(&data.join(&b'\n').repeat(n))?;
                self.span(start, self.pos);
                let more = (data.len() - 1) * n;
                if more > self.editor.num("report") {
                    self.tell(format!("{more} more line{}", plural(more)));
                }
                if follow {
                    return Ok(());
                }
                if self.pos.row != start.row {
                    self.pos = start;
                } else {
                    self.pos.col = prev(self.line(self.pos.row), self.pos.col);
                }
            }
            RegisterShape::Lines => {
                if self.editor.buffer.is_empty() {
                    // A text without lines still shows one, and keeps it.
                    self.editor.buffer.edit(0, 0, vec![Text::from(&b""[..])])?;
                }
                let at = match after {
                    true => self.editor.fold_end(self.pos.row),
                    false => self.editor.fold_start(self.pos.row) - 1,
                };
                let shifted = match self.aligned {
                    true => self.editor.indented_like(data, self.line(self.pos.row)),
                    false => data.to_vec(),
                };
                let lines: Vec<_> = (0..n).flat_map(|_| shifted.iter().cloned()).collect();
                let count = lines.len();
                self.editor.buffer.edit(at, 0, lines)?;
                let end = Pos::new(at + count, self.line(at + count).len());
                self.span(Pos::new(at + 1, 0), end);
                self.pos = if follow {
                    Pos::new((at + count + 1).min(self.end()), 0)
                } else {
                    Pos::new(at + 1, first(self.line(at + 1)))
                };
                if count > self.editor.num("report") {
                    self.tell(format!("{count} more line{}", plural(count)));
                }
            }
            RegisterShape::Block(width) => self.put_block(data, width, after, n, follow)?,
        }
        Ok(())
    }

    fn put_block(
        &mut self,
        data: &[Text],
        width: usize,
        after: bool,
        n: usize,
        follow: bool,
    ) -> Result<()> {
        let columns = self.columns();
        let Pos { row, col } = self.pos;
        let line = self.line(row);
        let col = if after { next(line, col) } else { col };
        let left = columns.width(&line[..col]);
        let mut changed = Vec::new();
        let mut end = 0;
        let mut size = 0usize;
        for (i, part) in data.iter().enumerate() {
            let line = self.line(row + i);
            let (at, short) = columns.reach(line, left);
            // The blanks count too: one long line can give them to every other.
            let wide = width.max(part.len()).saturating_mul(n);
            size = size.saturating_add(short).saturating_add(wide);
            if size > MOST_TEXT {
                return Err(TOO_LONG);
            }
            let mut text = line[..at].to_vec();
            text.resize(text.len() + short, b' ');
            for time in 0..n {
                text.extend_from_slice(part);
                let last = time + 1 == n && at == line.len();
                if !last && !self.trimmed {
                    let blanks = width.saturating_sub(columns.width(part));
                    text.resize(text.len() + blanks, b' ');
                }
            }
            end = text.len();
            let mut rest = &line[at..];
            if short > 0 && rest.starts_with(b"\t") {
                // The rest of a tab that the block goes into.
                let cells = columns.width(&line[..next(line, at)]) - left;
                text.resize(text.len() + cells, b' ');
                rest = &line[next(line, at)..];
            }
            text.extend_from_slice(rest);
            changed.push(Text::from(text));
        }
        let old = data.len().min(self.end() + 1 - row);
        let old = if self.editor.buffer.is_empty() {
            0
        } else {
            old
        };
        // Measured: undo counts the line below the block too.
        let below = row + old;
        if old == data.len() && below <= self.end() {
            changed.push(self.line(below).into());
        }
        let taken = old + changed.len() - data.len();
        self.editor.buffer.edit(row - 1, taken, changed)?;
        let corner = Pos::new(row, columns.reach(self.line(row), left).0);
        self.span(corner, Pos::new(row + data.len() - 1, end));
        if data.len() - old > self.editor.num("report") {
            let more = data.len() - old;
            self.tell(format!("{more} more line{}", plural(more)));
        }
        self.pos = if follow {
            Pos::new(row + data.len() - 1, end)
        } else {
            corner
        };
        Ok(())
    }

    /// End a selection, and keep it for gv and for the marks < and >.
    pub(crate) fn unselect(&mut self) {
        if let Some((anchor, shape)) = self.anchor.take() {
            self.keep_selection(anchor, self.pos, shape);
        }
    }

    /// Vim's reference manual, selection: whether a selection is there that can have the end of a
    /// line, as it cannot with "old".
    pub(crate) fn takes_end(&self) -> bool {
        self.anchor.is_some() && !self.keeps_end()
    }

    /// Whether the line break after a selection is never part of it.
    pub(crate) fn keeps_end(&self) -> bool {
        self.editor.value("selection") == b"old"
    }

    /// Vim's reference manual, selection: whether the end of a selection is not part of it.
    pub(crate) fn leaves_end(&self) -> bool {
        self.editor.value("selection") == b"exclusive"
    }

    /// The first and the last character of a selection, or the end of the last line. At least
    /// one character is selected.
    pub(crate) fn taken(&self, anchor: Pos, shape: Shape) -> (Pos, Pos) {
        let (from, to) = (anchor.min(self.pos), anchor.max(self.pos));
        (from, self.taken_up_to(from, to, shape))
    }

    fn taken_up_to(&self, from: Pos, to: Pos, shape: Shape) -> Pos {
        let text = !matches!(shape, Shape::Lines | Shape::Block);
        if from == to || !text || !self.leaves_end() {
            to
        } else if to.col > 0 {
            // The text can have changed since.
            let line = self.line(to.row);
            Pos::new(to.row, prev(line, to.col.min(line.len())))
        } else {
            Pos::new(to.row - 1, self.line(to.row - 1).len())
        }
    }

    fn keep_selection(&mut self, anchor: Pos, pos: Pos, shape: Shape) {
        if self.repeating {
            // Measured: what dot works on was not selected.
            return;
        }
        let (mut from, mut to) = (anchor.min(pos), anchor.max(pos));
        if shape == Shape::Lines {
            from.col = 0;
            to.col = self.line(to.row).len();
        }
        self.selected = Some(Selection {
            anchor,
            pos,
            shape,
            goal: (self.selected_to_end || self.goal == Some(usize::MAX)).then_some(usize::MAX),
            columns: [from.col, to.col],
            beyond: [(0, pos), (1, anchor)].map(|(at, place)| {
                let known = self.outside[at].filter(|(p, _)| *p == place);
                let known = known.filter(|_| shape == Shape::Block && self.frees_blocks());
                known.map(|(_, beyond)| beyond)
            }),
        });
        let _ = self.editor.buffer.mark(b'<', from.row, from.col);
        let _ = self.editor.buffer.mark(b'>', to.row, to.col);
    }

    /// The text that was put over a selection is the last selection now, in the same mode.
    fn select_put(&mut self, shape: Shape, before: (u64, Option<Selection>)) {
        let Some([from, to]) = self.editor.buffer.spanned() else {
            return;
        };
        let (from, mut to) = (Pos::new(from.0, from.1), Pos::new(to.0, to.1));
        if shape == Shape::Inclusive && self.leaves_end() {
            to.col = next(self.line(to.row), to.col);
            return self.keep_put(from, to, shape, before);
        }
        self.keep_put(from, self.clamp(to, false), shape, before);
    }

    fn keep_put(&mut self, from: Pos, to: Pos, shape: Shape, before: (u64, Option<Selection>)) {
        self.keep_selection(from, to, shape);
        self.replaced = Some(Replaced {
            file: self.editor.number(),
            sides: [before, (self.editor.buffer.revision(), self.selected)],
        });
    }

    /// Undoing that brings the selection back that the text went over, and redoing it the text.
    pub(crate) fn select_undone(&mut self) {
        let now = (self.editor.number(), self.editor.buffer.revision());
        let Some(known) = self.replaced.filter(|known| known.file == now.0) else {
            return;
        };
        let side = known.sides.iter().find(|side| side.0 == now.1);
        if let Some(last) = side.and_then(|side| side.1) {
            self.keep_selection(last.anchor, last.pos, last.shape);
            self.selected = Some(last);
        }
    }

    /// The last selection, for \%V in a pattern.
    pub(crate) fn selected_area(&self) -> Option<Area> {
        let (from, to, shape, goal) = match (self.anchor, self.selected) {
            (Some((anchor, shape)), _) => (anchor, self.pos, shape, self.goal),
            (None, Some(last)) => (last.anchor, last.pos, last.shape, last.goal),
            (None, None) => return None,
        };
        let (from, to) = (from.min(to), from.max(to));
        let place = |p: Pos| Place {
            row: p.row,
            col: p.col,
        };
        Some(match shape {
            Shape::Lines => Area::Lines(from.row, to.row),
            Shape::Block => {
                let to = self.clamp(to, true);
                let block = self.block_between(self.clamp(from, true), to, goal.is_some());
                Area::Block((block.top, block.bottom), (block.left, block.right))
            }
            _ => Area::Chars(place(from), place(self.taken_up_to(from, to, shape))),
        })
    }

    /// Measured: the name of the mode takes the place of what an earlier key of a mapping said.
    pub(crate) fn show_selecting(&mut self) {
        if self.editor.flag("showmode") && !self.normal && self.message_rows() == 1 {
            self.unsay();
        }
    }

    pub(crate) fn select_again(&mut self) -> Result<()> {
        let buffer = &self.editor.buffer;
        let (Ok(from), Ok(to)) = (buffer.marked(b'<'), buffer.marked(b'>')) else {
            return Err("No selection to make again");
        };
        let columns = [from.1, to.1];
        // The marks can be set without a selection, and moved after one.
        let set = Selection {
            anchor: Pos::new(from.0, from.1),
            pos: Pos::new(to.0, to.1),
            shape: self.selected.map_or(Shape::Inclusive, |last| last.shape),
            goal: None,
            columns,
            beyond: [None; 2],
        };
        let mut last = match self.selected {
            Some(last) if last.columns == columns => last,
            _ => set,
        };
        // The lines may have moved since.
        (last.anchor.row, last.pos.row) = match last.anchor.row <= last.pos.row {
            true => (from.0, to.0),
            false => (to.0, from.0),
        };
        if self.anchor.is_some() {
            self.unselect();
        }
        self.anchor = Some((self.clamp(last.anchor, true), last.shape));
        self.select_as_for(b"cmd");
        self.show_selecting();
        self.pos = last.pos;
        self.goal = last.goal;
        let at = |beyond: Option<usize>, p: Pos| beyond.map(|beyond| (p, beyond));
        self.outside = [
            at(last.beyond[0], last.pos),
            at(last.beyond[1], last.anchor),
        ];
        Ok(())
    }

    /// Select so many times as much as the last operator took, or so many characters or lines.
    pub(crate) fn select_again_by(&mut self, count: usize, shape: Shape) {
        let size = self.operated.unwrap_or(Size {
            shape,
            rows: 0,
            width: 1,
            to_end: false,
        });
        // Text on one line has more columns then, and other text more lines.
        let text = size.shape == Shape::Inclusive;
        // A block that is the first selection is as wide as the count.
        let text = text || self.operated.is_none() && shape == Shape::Block;
        let size = Size {
            rows: if text && size.rows == 0 {
                0
            } else {
                (size.rows + 1) * count - 1
            },
            width: if text && size.rows > 0 {
                size.width
            } else {
                size.width * count
            },
            ..size
        };
        self.select_size(size);
        self.sized = None;
    }

    /// Select as much text as a change took, for a repeat of it.
    pub(crate) fn select_size(&mut self, size: Size) {
        let columns = self.columns();
        let start = self.pos;
        let row = (start.row + size.rows).min(self.end());
        if size.shape == Shape::Exclusive {
            // Only how far down the text went is repeated.
            let col = if size.to_end { usize::MAX } else { start.col };
            self.pos = self.clamp(Pos::new(row, col), false);
            return;
        }
        let line = self.line(row);
        let end = match size.shape {
            Shape::Block => {
                // A line that is too short for the block does not make it narrower.
                let left = columns.width(&self.line(start.row)[..start.col]);
                let right = left + size.width - 1;
                let end = match columns.width(line) <= right && self.operated.is_none() {
                    // Measured: a first selection can have the end of its line.
                    true => line.len(),
                    false => columns.at_column(line, right),
                };
                let end = Pos::new(row, end);
                self.sized = Some((left, right));
                end
            }
            Shape::Lines => self.clamp(Pos::new(row, start.col), false),
            _ => {
                let last = size.width - 1;
                if size.to_end {
                    Pos::new(row, line.len())
                } else if size.rows == 0 {
                    // The first character that starts there or after it.
                    let last = columns.width(&line[..start.col]) + last;
                    let mut cells = columns.cells_of(line);
                    let end = cells.find(|&(_, col, _)| col >= last);
                    Pos::new(row, end.map_or(line.len(), |(at, _, _)| at))
                } else if last >= columns.width(line) {
                    Pos::new(row, line.len())
                } else {
                    Pos::new(row, columns.at_column(line, last))
                }
            }
        };
        self.anchor = Some((start, size.shape));
        self.pos = match self.leaves_end() && size.shape == Shape::Inclusive {
            true => self.selection_end(end),
            false => end,
        };
        self.goal = size.to_end.then_some(usize::MAX);
    }

    /// The block that is selected between two places. With `to_end` it goes to the ends of the
    /// lines.
    pub(crate) fn block_between(&self, a: Pos, b: Pos, to_end: bool) -> Block {
        let mut block = self.block_around(a, b, to_end);
        // Measured: a block whose lower end is on the left has the column of its end.
        if self.leaves_end() && !to_end && self.sized.is_none() {
            let columns = self.columns();
            let (a, b) = (a.min(b), a.max(b));
            let edge = |p: Pos| {
                let (least, most) = self.past(p).unwrap_or_default();
                let col = columns.width(&self.line(p.row)[..p.col.min(self.line(p.row).len())]);
                (col + least, col + most)
            };
            if edge(a).0 < edge(b).1 {
                block.right = edge(b).1 - 1;
            }
        }
        block
    }

    /// How far a corner of a block is past its place at least and at most, if it can be.
    fn past(&self, p: Pos) -> Option<(usize, usize)> {
        let here = self.outside.iter().flatten().filter(|known| known.0 == p);
        let here = here.map(|&(_, beyond)| beyond);
        let (least, most) = (here.clone().min()?, here.max()?);
        self.frees_blocks().then_some((least, most))
    }

    /// The block with two places in its corners.
    fn block_around(&self, a: Pos, b: Pos, to_end: bool) -> Block {
        let columns = self.columns();
        let span = |p: Pos| {
            let line = self.line(p.row);
            let left = columns.width(&line[..p.col.min(line.len())]);
            if matches!(line.get(p.col), None | Some(b'\t')) && self.frees_blocks() {
                let (least, most) = self.past(p).unwrap_or_default();
                return (left + least, left + most);
            }
            let end = columns.width(&line[..next(line, p.col.min(line.len()))]);
            (left, end.saturating_sub(1).max(left))
        };
        let ((a_left, a_right), (b_left, b_right)) = (span(a), span(b));
        let (left, right) = self
            .sized
            .unwrap_or((a_left.min(b_left), a_right.max(b_right)));
        Block {
            top: a.row.min(b.row),
            bottom: a.row.max(b.row),
            left,
            right: if to_end { usize::MAX } else { right },
        }
    }

    /// The block that is selected.
    pub(crate) fn block(&self) -> Option<Block> {
        match self.anchor {
            Some((anchor, Shape::Block)) => {
                Some(self.block_between(anchor, self.pos, self.goal == Some(usize::MAX)))
            }
            _ => None,
        }
    }

    /// The bytes of a line that a block takes.
    pub(crate) fn block_part(&self, row: usize, block: Block) -> std::ops::Range<usize> {
        self.part(row, block).map_or(0..0, |p| p.start..p.end)
    }

    fn part(&self, row: usize, block: Block) -> Option<Part> {
        let columns = self.columns();
        let line = self.line(row);
        let mut part = None;
        for (i, col, cells) in columns.cells_of(line) {
            let end = col + cells;
            if end <= block.left || col > block.right || cells == 0 {
                if let Some(Part { end, .. }) = part.as_mut().filter(|_| cells == 0) {
                    *end = next(line, i);
                }
                continue;
            }
            let part = part.get_or_insert(Part {
                start: i,
                end: i,
                before: block.left.saturating_sub(col),
                after: 0,
                cells: 0,
            });
            part.end = next(line, i);
            part.after = end.saturating_sub(block.right.saturating_add(1));
            part.cells = end - part.after - block.left;
        }
        part
    }

    /// The columns of a block. One without a right edge has one more than its longest line.
    fn block_width(&self, block: Block) -> usize {
        if block.right < usize::MAX {
            return block.right - block.left + 1;
        }
        let parts = (block.top..=block.bottom).filter_map(|row| self.part(row, block));
        parts.map(|part| part.cells).max().unwrap_or(0) + 1
    }

    /// The text of a part, with spaces for the cells of a character that is cut.
    fn part_text(&self, row: usize, part: &Part) -> Vec<u8> {
        let columns = self.columns();
        let line = self.line(row);
        let mut out = Vec::new();
        for (i, _, cells) in columns.cells_of(line) {
            if i < part.start || i >= part.end {
                continue;
            }
            let end = next(line, i);
            let cut = if i == part.start { part.before } else { 0 }
                + if end == part.end { part.after } else { 0 };
            if cut > 0 {
                out.resize(out.len() + cells - cut, b' ');
            } else {
                out.extend_from_slice(&line[i..end]);
            }
        }
        out
    }

    pub(crate) fn operate_block(&mut self, op: u8, block: Block, n: usize) -> Result<()> {
        let rows = block.top..=block.bottom;
        let columns = self.columns();
        let corner = |vi: &Self| {
            let line = vi.line(block.top);
            Pos::new(block.top, columns.reach(line, block.left).0)
        };
        let from = corner(self);
        self.set_place(from);
        if op == b'@' {
            let edge = columns.at_column(self.line(block.bottom), block.right);
            let to = Pos::new(block.bottom, edge);
            return self.operate_asked(from, to, "block");
        }
        if matches!(op, b'!' | b'=') {
            return self.operate(op, from, Pos::new(block.bottom, 0), true, false);
        }
        if matches!(op, b'd' | b'c' | b'y') {
            let mut text = Vec::<Text>::new();
            let width = self.block_width(block);
            let free = self.frees_blocks() && !self.trimmed;
            if free && width.saturating_mul(block.bottom - block.top + 1) > MOST_TEXT {
                return Err(TOO_LONG);
            }
            // A line that ends before the block is blank there. All such lines share the
            // blanks, because one long line can make them many.
            let mut blanks = None;
            for row in rows.clone() {
                text.push(match self.part(row, block) {
                    Some(part) => {
                        let mut text = self.part_text(row, &part);
                        if free {
                            text.resize(text.len() + width - part.cells, b' ');
                        }
                        let blanks = text.iter().rev().take_while(|b| blank(b)).count();
                        let end = text.len() - if self.trimmed { blanks } else { 0 };
                        Text::from(&text[..end])
                    }
                    None if self.trimmed => Text::default(),
                    None if free || columns.width(self.line(row)) < block.left => blanks
                        .get_or_insert_with(|| Text::from(vec![b' '; width]))
                        .clone(),
                    None => Text::default(),
                });
            }
            let bare = text.len() == 1 && free && self.line(block.top).is_empty();
            if op == b'd' && (bare || text.len() == 1 && text[0].is_empty()) {
                self.pos = from;
                self.editor.buffer.touch(from.row);
                return Ok(());
            }
            let width = width - usize::from(block.right == usize::MAX);
            let large = block.top != block.bottom;
            self.including = true;
            self.store(text, RegisterShape::Block(width), op, large)?;
        }
        // The marks [ and ] are its corners, which are the same column after a deletion.
        let right = match op {
            b'd' | b'c' => block.left,
            _ => block.right,
        };
        let last = columns.at_column(self.line(block.bottom), right);
        let corners = ((from.row, from.col), (block.bottom, last));
        if op == b'y' {
            self.editor.buffer.span(corners.0, corners.1);
            self.pos = from;
            self.report_copied(block.bottom - block.top + 1, "block of ");
            return Ok(());
        }
        if matches!(op, b'd' | b'c') {
            self.enter_change(from);
        }
        let mut changed = Vec::new();
        let mut reached = Vec::new();
        for row in rows {
            let line = self.line(row);
            if columns.width(line) >= block.left || self.frees_blocks() {
                reached.push(row);
            }
            let new = match (op, self.part(row, block)) {
                (b'<' | b'>', _) => {
                    let (at, short) = columns.reach(line, block.left);
                    if short > 0 && line.get(at) != Some(&b'\t') || line.is_empty() {
                        line.to_vec()
                    } else {
                        // The blanks before the block are part of the gap too.
                        let old = line[at..].iter().take_while(|b| blank(b)).count();
                        let before = line[..at].iter().rev().take_while(|b| blank(b)).count();
                        let (at, old) = match op {
                            b'>' => (at - before, old + before),
                            _ => (at, old),
                        };
                        let from = columns.width(&line[..at]);
                        let blanks = columns.width(&line[..at + old]) - from;
                        // Measured: the steps are those of the blanks there, wherever they are.
                        let step = n * self.editor.shift_stops().apart(blanks);
                        let blanks = if op == b'>' {
                            blanks + step
                        } else {
                            blanks.saturating_sub(step)
                        };
                        let gap = self.editor.gap(from, blanks);
                        [&line[..at], &gap, &line[at + old..]].concat()
                    }
                }
                (_, None) => line.to_vec(),
                (b'd' | b'c', Some(part)) => {
                    let mut new = line[..part.start].to_vec();
                    new.resize(new.len() + part.before + part.after, b' ');
                    new.extend_from_slice(&line[part.end..]);
                    new
                }
                (_, Some(part)) => [
                    &line[..part.start],
                    &cased(&line[part.start..part.end], op),
                    &line[part.end..],
                ]
                .concat(),
            };
            changed.push(Text::from(new));
        }
        self.editor
            .buffer
            .edit(block.top - 1, changed.len(), changed)?;
        self.editor.buffer.span(corners.0, corners.1);
        self.pos = match op {
            b'>' => from,
            _ => corner(self),
        };
        let count = block.bottom - block.top + 1;
        match op {
            b'<' | b'>' => self.report_shift(count, op.into(), n),
            b'u' | b'U' | b'~' | b'?' => self.report(count, "changed"),
            _ => (),
        }
        if op == b'c' {
            let edge = match self.frees_blocks() {
                true => Edge::Padded(block.left),
                false => Edge::Column(block.left),
            };
            self.begin_block(reached, edge, None)?;
        }
        Ok(())
    }

    /// The commands that act on a selection. Returns whether this was one.
    pub(crate) fn selection_command(&mut self, keys: Keys, count: usize) -> Result<bool> {
        let Some((anchor, shape)) = self.anchor else {
            return Ok(false);
        };
        let k = keys.1;
        let n = count.max(1);
        let to_end = self.selected_to_end;
        match keys {
            (0, b'v' | b'V' | 22) => {
                let new = match k {
                    b'v' => Shape::Inclusive,
                    b'V' => Shape::Lines,
                    _ => Shape::Block,
                };
                if new == shape {
                    self.unselect();
                } else {
                    self.anchor = Some((anchor, new));
                    self.select_as_for(b"cmd");
                }
                return Ok(true);
            }
            (0, b'o' | b'O') => {
                if k == b'O' && self.is_free() {
                    let columns = self.columns();
                    let col = |p: Pos, at: usize| {
                        let past = self.outside[at].filter(|known| known.0 == p);
                        columns.width(&self.line(p.row)[..p.col]) + past.map_or(0, |past| past.1)
                    };
                    let (a, b) = (col(anchor, 1), col(self.pos, 0));
                    let (here, anchor) =
                        (self.place_at(self.pos.row, a), self.place_at(anchor.row, b));
                    self.pos = here.0;
                    self.anchor = Some((anchor.0, shape));
                    self.outside = [Some(here), Some(anchor)];
                } else if k == b'O' && shape == Shape::Block {
                    // The other corner on the same line.
                    let columns = self.columns();
                    let col = |p: Pos| columns.width(&self.line(p.row)[..p.col]);
                    let (a, b) = (col(anchor), col(self.pos));
                    let block = self.block_between(anchor, self.pos, to_end);
                    self.sized = (!to_end).then_some((block.left, block.right));
                    if self.leaves_end() && anchor.row != self.pos.row && !to_end {
                        self.other_corners(anchor, block);
                        return Ok(true);
                    }
                    let anchor = Pos::new(anchor.row, columns.at_column(self.line(anchor.row), b));
                    self.pos.col = columns.at_column(self.line(self.pos.row), a);
                    self.anchor = Some((anchor, shape));
                } else {
                    self.anchor = Some((self.pos, shape));
                    self.pos = anchor;
                    self.outside.swap(0, 1);
                }
                return Ok(true);
            }
            (b'g', b'v') => {
                self.select_again()?;
                return Ok(true);
            }
            (b'g', b'h' | b'H' | 8) => {
                let new = match k {
                    b'h' => Shape::Inclusive,
                    b'H' => Shape::Lines,
                    _ => Shape::Block,
                };
                if new == shape {
                    // Measured.
                    self.unselect();
                    return Err("No character");
                }
                self.anchor = Some((anchor, new));
                self.select = Select::Yes;
                self.show_selecting();
                return Ok(true);
            }
            (b'g', b'V') => {
                self.reselects = false;
                return Ok(true);
            }
            // Ctrl-G, and Ctrl-O once more
            (0, 7) | (0, 15) if k == 7 || matches!(self.select, Select::Once(_)) => {
                self.select = Select::Yes;
                self.show_selecting();
                return Ok(true);
            }
            _ => (),
        }
        if keys.0 == b'z' && b"cCdDfFoO".contains(&k) {
            let start = anchor.min(self.pos);
            let end = anchor.row.max(self.pos.row);
            let rows = (start.row, self.editor.fold_end(end));
            self.unselect();
            self.keys.clear();
            if k | 0x20 == b'f' {
                self.editor.start_folds()?;
            }
            // Measured: the cursor goes to the first line, or to the start of its fold.
            let first = self.editor.fold_start(rows.0);
            self.pos = match first < rows.0 || shape == Shape::Lines {
                true => Pos::new(first, 0),
                false => start,
            };
            self.locate();
            match k {
                b'f' | b'F' => {
                    self.goal = Some(0);
                    self.locate();
                    self.editor.make_fold((first, rows.1))?;
                }
                _ => self.turn_folds(k, rows, count)?,
            }
            return Ok(true);
        }
        if keys == (0, b'!') {
            // Measured: dot repeats the command line, for the same lines.
            self.keys = b":'<,'>!".iter().copied().map(Key::Byte).collect();
            self.leave_selection();
            self.ask_filter("'<,'>!");
            return Ok(true);
        }
        let (op, lines) = match keys {
            (0, b'd' | b'x') => (b'd', false),
            (b'z', b'y' | b'p' | b'P') => (k, false),
            (0, b'X' | b'D') => (b'd', true),
            (0, b'y') => (b'y', false),
            (0, b'Y') => (b'y', true),
            (0, b'c' | b's') => (b'c', false),
            (0, b'S' | b'R') | (b'g', b'R') => (b'c', true),
            (0, b'C') => (b'c', true),
            (0, b'<' | b'>' | b'J' | b'p' | b'P') | (b'g', b'p' | b'P') => (k, false),
            (0 | b'g', b'u' | b'U' | b'~') | (b'g', b'?') => (k, false),
            (0, b'=') => (k, true),
            (b'g', b'q' | b'w') => (k, true),
            (b'g', b'@') => (k, false),
            (b'g', b'J') => (b'j', false),
            (b'[' | b']', b'p' | b'P') => {
                self.aligned = true;
                let result = self.selection_command((0, b'p'), count);
                self.aligned = false;
                return result;
            }
            (0 | b'g', 1 | 24) => (k, false),
            (0, b'I' | b'A') if shape == Shape::Block => (k, false),
            (0, b'I' | b'A') => (k, false),
            _ => return Ok(false),
        };
        if matches!(op, b'd' | b'c' | b'p' | b'P') {
            // Vim's reference manual, Select-mode-mapping: a mapping does not bring it back.
            self.reselects = false;
        }
        self.origin = self.pos;
        let goal = self.goal.unwrap_or_else(|| self.goal_here(&self.rows()));
        let cursor = self.pos;
        let anchor = self.end_selection(anchor, shape);
        let whole = lines || shape == Shape::Lines;
        let keeps = matches!(op, b'<' | b'>') && shape != Shape::Block || op == b'd' && whole;
        if keeps && !self.editor.flag("startofline") {
            // Measured: the column of the cursor counts, and not where the selection starts.
            self.goal = Some(goal);
        }
        let mut typed = Vec::new();
        if count > 0 {
            typed.extend(count.to_string().bytes().map(Key::Byte));
        }
        if keys.0 != 0 {
            typed.push(Key::Byte(keys.0));
        }
        typed.push(Key::Byte(k));
        let size = self.size(anchor, shape, to_end);
        self.operated = Some(size);
        if op != b'y' {
            self.changed_selection(size, typed);
        }
        let (from, end) = (anchor.min(self.pos), anchor.max(self.pos));
        if matches!(op, 1 | 24) {
            let block = self.block_between(anchor, self.pos, to_end);
            let block = (shape == Shape::Block).then_some(block);
            let places = (from.row..=end.row).map(|row| match block {
                Some(block) => self.block_part(row, block),
                None if shape == Shape::Lines => 0..self.line(row).len(),
                None => {
                    let line = self.line(row).len();
                    let start = if row == from.row { from.col } else { 0 };
                    let last = self.selection_end(end);
                    start..if row == last.row {
                        last.col.min(line)
                    } else {
                        line
                    }
                }
            });
            let places: Vec<_> = places.collect();
            let mut from = from;
            if shape == Shape::Block {
                // The corner of the block, whichever way it was selected.
                from.col = places.first().map_or(from.col, |place| place.start);
            }
            if shape == Shape::Lines && anchor.row <= self.pos.row && !self.repeating {
                from.col = 0;
            }
            self.set_place(from);
            self.add_to_each(from, places, n, k == 24, keys.0 == b'g')?;
            return Ok(true);
        }
        if shape == Shape::Block && !matches!(op, b'J' | b'j' | b'p' | b'P') {
            let keep = matches!(k, b'S' | b'R');
            if !keep {
                let mut block = self.block_between(anchor, self.pos, to_end);
                let to_end = to_end || matches!(k, b'D' | b'C');
                if to_end {
                    block.right = usize::MAX;
                }
                if matches!(op, b'I' | b'A') {
                    let columns = self.columns();
                    // Measured: undoing it goes to where the text went in.
                    self.set_place(match op {
                        b'A' => {
                            let line = self.line(block.top);
                            let edge = columns.reach(line, block.right.saturating_add(1)).0;
                            Pos::new(block.top, edge)
                        }
                        _ => from,
                    });
                    let reached =
                        |&row: &usize| op == b'A' || columns.width(self.line(row)) >= block.left;
                    let rows: Vec<_> = (block.top..=block.bottom).filter(reached).collect();
                    let edge = match op {
                        b'I' => Edge::Column(block.left),
                        _ if to_end => Edge::End,
                        _ => {
                            let blanks = |&row: &usize| {
                                (block.right + 1).saturating_sub(columns.width(self.line(row)))
                            };
                            if rows.iter().map(blanks).sum::<usize>() > MOST_TEXT {
                                return Err(TOO_LONG);
                            }
                            Edge::Padded(block.right + 1)
                        }
                    };
                    self.begin_block(rows, edge, Some(block.left))?;
                    return Ok(true);
                }
                self.operate_block(op, block, n)?;
                return Ok(true);
            }
        }
        let lines = lines || shape == Shape::Lines;
        let mut from = from;
        if lines && anchor.row <= self.pos.row && !self.repeating {
            from.col = 0;
        }
        match op {
            b'J' | b'j' => {
                self.pos = from;
                self.set_place(from);
                self.join(from.row, end.row.max(from.row + 1), op == b'j')?;
            }
            b'<' | b'>' => self.shift(from, end.row, op == b'>', n)?,
            b'p' | b'P' => {
                let before = (self.editor.buffer.revision(), self.selected);
                self.put_over(
                    from,
                    end,
                    shape,
                    n,
                    op == b'P' && keys.0 == 0,
                    keys.0 == b'g',
                )?;
                self.select_put(shape, before);
            }
            b'I' | b'A' => {
                // With "exclusive" the place of the cursor counts too.
                let (from, end) = (anchor.min(cursor), anchor.max(cursor));
                let line = self.line(end.row);
                // Measured: a Tab at the start counts, as it ends further on.
                let wide = self.columns().width(&line[..next(line, 0)]) > 1;
                let col = match cursor.col {
                    col if op == b'I' && cursor.row < anchor.row => col,
                    _ if op == b'I' => 0,
                    col if wide && !to_end && (col == 0 || cursor.row < end.row) => next(line, 0),
                    col if col == 0 || cursor.row < end.row => 0,
                    _ if to_end => prev(line, line.len()),
                    col => next(line, col),
                };
                let row = if op == b'I' { from.row } else { end.row };
                // A repeat inserts at the cursor, or after it if this one moved on.
                let again = if op == b'A' && col > 0 && !to_end {
                    b'a'
                } else {
                    b'i'
                };
                self.keys = vec![Key::Byte(again)];
                self.size = Some(Size {
                    shape: Shape::Exclusive,
                    rows: row - from.row,
                    ..size
                });
                self.pos = Pos::new(row, col);
                // Undoing it goes to where the text went in.
                self.place();
                self.begin(n, false);
            }
            _ => {
                let to = if lines { end } else { self.selection_end(end) };
                self.including = lines || to.row == end.row;
                self.operate(op, from, to, lines, false)?;
            }
        }
        Ok(true)
    }

    /// Measured: with "exclusive" the lower corner is behind the block when it is on the right.
    fn other_corners(&mut self, anchor: Pos, block: Block) {
        let columns = self.columns();
        let col = |p: Pos| columns.width(&self.line(p.row)[..p.col]);
        let (upper, lower) = (anchor.min(self.pos), anchor.max(self.pos));
        let (up, low) = match col(lower) > col(upper) {
            true => (block.right, block.left),
            false => (block.left, block.right + 1),
        };
        let up = Pos::new(upper.row, columns.at_column(self.line(upper.row), up));
        let low = Pos::new(lower.row, columns.at_column(self.line(lower.row), low));
        let first = anchor.row == upper.row;
        let (anchor, pos) = if first { (up, low) } else { (low, up) };
        self.anchor = Some((anchor, Shape::Block));
        self.pos = pos;
    }

    /// Take whole lines away as text, and start insert mode in their place.
    pub(crate) fn change_lines(&mut self, anchor: Pos) -> Result<()> {
        self.take_count()?;
        self.changeable()?;
        let (first, last) = (anchor.row.min(self.pos.row), anchor.row.max(self.pos.row));
        let to_end = self.goal == Some(usize::MAX);
        self.origin = self.pos;
        self.end_selection(anchor, Shape::Lines);
        let size = self.size(anchor, Shape::Lines, to_end);
        self.operated = Some(size);
        self.changed_selection(size, Vec::new());
        let to = match last < self.end() && !self.keeps_end() {
            true => Pos::new(last + 1, 0),
            false => Pos::new(last, self.line(last).len()),
        };
        self.including = true;
        self.operate(b'c', Pos::new(first, 0), to, false, false)
    }

    /// End a selection at the command that uses it. The cursor is on its last character then, or
    /// on its first. Returns the other one.
    fn end_selection(&mut self, anchor: Pos, shape: Shape) -> Pos {
        self.anchor = None;
        self.choosing = true;
        self.keep_selection(anchor, self.pos, shape);
        self.goal = None;
        let (from, to) = self.taken(anchor, shape);
        let back = self.pos < anchor;
        self.pos = if back { from } else { to };
        if back {
            to
        } else {
            from
        }
    }

    /// Up to where a selection goes: past its last character, and past the end of the line
    /// if it went there.
    pub(crate) fn selection_end(&self, end: Pos) -> Pos {
        let line = self.line(end.row);
        if end.col < line.len() {
            Pos::new(end.row, next(line, end.col))
        } else if end.row < self.end() && !self.keeps_end() {
            Pos::new(end.row + 1, 0)
        } else {
            Pos::new(end.row, line.len())
        }
    }

    fn size(&self, anchor: Pos, shape: Shape, to_end: bool) -> Size {
        let (from, end) = (anchor.min(self.pos), anchor.max(self.pos));
        let rows = end.row - from.row;
        let width = match shape {
            Shape::Block => {
                let block = self.block_between(anchor, self.pos, false);
                block.right - block.left + 1
            }
            Shape::Lines => 1,
            _ => {
                // On one line the columns that it takes, and else the last column.
                let columns = self.columns();
                let line = self.line(end.row);
                let start = if rows == 0 { from.col } else { 0 };
                let last = columns.width(&line[..next(line, end.col.min(line.len()))]);
                let past = usize::from(end.col >= line.len());
                (last + past)
                    .saturating_sub(columns.width(&line[..start]))
                    .max(1)
            }
        };
        Size {
            shape,
            rows,
            width,
            to_end,
        }
    }

    fn replace_selection(&mut self, character: &[u8], entered: bool) -> Result<()> {
        let Some((anchor, shape)) = self.anchor else {
            return Ok(());
        };
        let to_end = self.goal == Some(usize::MAX);
        self.take_count()?;
        let anchor = self.end_selection(anchor, shape);
        let size = self.size(anchor, shape, to_end);
        self.operated = Some(size);
        let typed = vec![Key::Byte(b'r')];
        let typed = if entered {
            [typed, vec![Key::Enter]].concat()
        } else {
            [typed, character.iter().map(|&b| Key::Byte(b)).collect()].concat()
        };
        self.changed_selection(size, typed);
        let with: &[u8] = if entered { b"\n" } else { character };
        let (from, end) = (anchor.min(self.pos), anchor.max(self.pos));
        let to = self.selection_end(end);
        let block = self.block_between(anchor, self.pos, to_end);
        let mut changed = Vec::new();
        let free = shape == Shape::Block && self.frees_blocks() && !to_end;
        let rows = end.row - from.row + 1;
        if free && block.right.saturating_mul(rows) > MOST_TEXT {
            return Err(TOO_LONG);
        }
        for row in from.row..=end.row {
            let line = self.line(row);
            let mut new;
            let width = if free { self.columns().width(line) } else { 0 };
            if free && width <= block.right {
                // Blanks lead to the block, and its columns are all filled.
                let (at, short) = self.columns().reach(line, block.left);
                new = line[..at].to_vec();
                new.resize(new.len() + short, b' ');
                new.extend(with.repeat(block.right + 1 - block.left));
                changed.push(new);
                continue;
            }
            if shape == Shape::Block {
                let Some(part) = self.part(row, block) else {
                    changed.push(line.to_vec());
                    continue;
                };
                new = line[..part.start].to_vec();
                new.resize(new.len() + part.before, b' ');
                // Each cell is replaced, up to the end of a character that the block cuts.
                // A tab that it cuts has blanks there.
                let last = prev(line, part.end);
                let after = if line[last] == b'\t' { part.after } else { 0 };
                new.extend(with.repeat(part.cells + part.after - after));
                new.resize(new.len() + after, b' ');
                new.extend_from_slice(&line[part.end..]);
            } else {
                let lines = shape == Shape::Lines;
                let lo = if !lines && row == from.row {
                    from.col
                } else {
                    0
                };
                let hi = if !lines && row == to.row {
                    to.col
                } else {
                    line.len()
                };
                new = line[..lo].to_vec();
                new.extend(with.repeat(line[lo..hi].units().count()));
                new.extend_from_slice(&line[hi..]);
            }
            changed.push(new);
        }
        let count = changed.len();
        let lines = changed
            .iter()
            .flat_map(|line| line.split(|&b| b == b'\n'))
            .map(Text::from)
            .collect();
        self.pos = match shape {
            Shape::Lines => Pos::new(from.row, 0),
            Shape::Block => Pos::new(
                block.top,
                self.columns().reach(self.line(from.row), block.left).0,
            ),
            _ => from,
        };
        self.set_place(self.pos);
        self.editor.buffer.edit(from.row - 1, count, lines)
    }

    /// Put a register in the place of a selection.
    fn put_over(
        &mut self,
        from: Pos,
        end: Pos,
        shape: Shape,
        n: usize,
        keep: bool,
        follow: bool,
    ) -> Result<()> {
        let name = self.register.take().unwrap_or(b'"');
        // A register can hold a text of no characters, which is not the same as nothing.
        let empty = || (vec![Text::default()], RegisterShape::Chars);
        let row = self.pos.row;
        let found = match self.contents(name) {
            Err(_) if self.editor.buffer.register(name).is_some() => Ok(empty()),
            found => found,
        };
        let lines = shape == Shape::Lines;
        let to = if lines { end } else { self.selection_end(end) };
        let last = end.row == self.end();
        let short = end.col >= prev(self.line(end.row), self.line(end.row).len());
        // Measured: dot repeats the deletion, and puts nothing. After P it keeps no text either.
        self.keys = vec![Key::Byte(b'd')];
        if keep {
            self.register = Some(b'_');
            self.keys = b"\"_d".iter().copied().map(Key::Byte).collect();
        }
        let (data, kind) = match found {
            Ok(found) => found,
            Err(error) => {
                // The selection is gone all the same.
                if shape == Shape::Block {
                    let block = self.block_between(from, end, self.selected_to_end);
                    self.operate_block(b'd', block, 1)?;
                } else {
                    self.operate(b'd', from, to, lines, false)?;
                }
                let why = self.editor.blame(&[name], error);
                self.complain(why);
                self.failed = true;
                return Ok(());
            }
        };
        if shape == Shape::Block {
            let block = self.block_between(from, end, self.selected_to_end);
            let size: usize = data.iter().map(|line| line.len()).sum();
            let rows = block.bottom - block.top + 1;
            if size.saturating_mul(n).saturating_mul(rows) > MOST_TEXT {
                return Err(TOO_LONG);
            }
            self.operate_block(b'd', block, 1)?;
            if kind == RegisterShape::Lines {
                // Measured: lines go below the row that the cursor was in, or above the block
                // with P.
                self.unsay();
                self.pos.row = if keep { block.top } else { row };
                return self.put_text(&data, kind, !keep, n, follow);
            }
            if kind == RegisterShape::Chars && data.len() == 1 {
                // Text from within a line goes into each line of the block.
                self.unsay();
                let text = data[0].repeat(n);
                let at = self.pos;
                for row in block.top..=block.bottom {
                    let line = self.line(row);
                    let (col, short) = self.columns().reach(line, block.left);
                    if short == 0 {
                        let line = [&line[..col], &text, &line[col..]].concat();
                        self.editor.buffer.edit(row - 1, 1, vec![line.into()])?;
                    }
                }
                let last = text.len().saturating_sub(usize::from(!follow));
                self.pos = Pos::new(at.row, at.col + last);
                self.span(at, Pos::new(at.row, at.col + text.len()));
                return Ok(());
            }
        } else {
            self.operate(b'd', from, to, lines, false)?;
        }
        self.unsay();
        if data.iter().all(|line| line.is_empty()) && kind == RegisterShape::Chars && !lines {
            self.span(self.pos, self.pos);
            return Ok(());
        }
        if lines {
            // Pieces of lines go in as lines too.
            let kind = RegisterShape::Lines;
            if self.editor.buffer.is_empty() {
                let lines = (0..n).flat_map(|_| data.iter().cloned()).collect();
                self.editor.buffer.edit(0, 0, lines)?;
                self.editor.buffer.span_lines(1, self.end());
                let row = if follow { self.end() } else { 1 };
                self.pos = Pos::new(row, first(self.line(row)));
                return Ok(());
            }
            self.put_text(&data, kind, last, n, follow)
        } else if kind == RegisterShape::Lines {
            // The lines go between what is left of the line on both sides.
            let line = self.line(self.pos.row);
            let at = from.col.min(line.len());
            let (a, b) = (Text::from(&line[..at]), Text::from(&line[at..]));
            let row = self.pos.row;
            let old = usize::from(!self.editor.buffer.is_empty());
            self.editor.buffer.edit(row - 1, old, vec![a, b])?;
            self.pos = Pos::new(row, 0);
            self.put_text(&data, kind, true, n, follow)
        } else {
            let after = short && from.row == self.pos.row && self.pos.col < from.col;
            self.put_text(&data, kind, after, n, follow)
        }
    }
}
