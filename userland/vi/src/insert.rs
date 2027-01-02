//! Insert and replace mode, as Vim's reference manual describes them (insert.txt).
use crate::complete::{Completion, Prefix};
use crate::digraph::{Pair, Taken};
use crate::edit::{
    word, Result, Text, Visual, ESCAPE, EXPRESSION, LEAVE, NO_CHARACTER, NO_COMMAND,
};
use crate::format::ends_short;
use crate::motion::{blank, next, prev, Keys, Pos, Shape};
use crate::operate::{MOST_TEXT, TOO_LONG};
use bu_bytes::ByteSlice;
use bu_lines::{
    comments::{numbered, After, End},
    settings::pairs,
    RegisterShape, Stops,
};
use bu_screen::Key;

impl Insertion {
    /// The text is another one now, and the insertion starts at a place in it.
    pub(crate) fn moved_to(&mut self, start: Pos) {
        (self.start, self.block) = (start, None);
        self.replaced.clear();
    }
    /// The places in the text that it keeps.
    pub(crate) fn places(&mut self) -> [Option<&mut Pos>; 5] {
        [
            Some(&mut self.start),
            self.before.as_mut(),
            self.completed.as_mut(),
            Some(&mut self.from.0),
            Self::completes_from_mut(&mut self.completion),
        ]
    }
}
/// What an insertion remembers until Escape.
#[derive(Default)]
pub struct Insertion {
    /// The text of the last insertion, which Ctrl-A types again.
    pub(crate) last: Vec<u8>,
    /// Ctrl-O runs one command and comes back. If the cursor was past the last character,
    /// it keeps the line.
    pub(crate) once: Option<Option<usize>>,
    /// Where that was, and the state of the text then.
    pub(crate) from: (Pos, u64),
    /// Ctrl-\\ Ctrl-O asked for the command, which finds the cursor past the last character.
    pub(crate) stays: bool,
    /// The command that Ctrl-O ran was :stopinsert.
    pub(crate) stops: bool,
    pub(crate) start: Pos,
    /// Where text was typed first, before the cursor went somewhere else, for Ctrl-U and Ctrl-W.
    before: Option<Pos>,
    /// Text was typed and erased again, or erased by Backspace, which counts for that too.
    retyped: bool,
    /// The cursor went somewhere else since the insertion began.
    pub(crate) goes_on: bool,
    /// How many keys there were before the last one that asked for another.
    asked: usize,
    copies: usize,
    /// Each copy goes on a new line.
    open: bool,
    replace: bool,
    /// Replace mode writes over the columns of the screen, and not over characters.
    cells: bool,
    replaced: Vec<Replaced>,
    /// The text so far, as it was typed.
    pub(crate) typed: Vec<u8>,
    /// The line has only the blanks that autoindent put there.
    pub(crate) indented: bool,
    /// Ctrl-T or Ctrl-D changed them.
    shifted: bool,
    /// The marks of a comment that the line got, and the key that ends it right after them.
    closes: Option<(Vec<u8>, End)>,
    /// The line was longer than textwidth when the insertion started.
    long: bool,
    /// The indent was typed, and cindent leaves it alone.
    pub(crate) own_indent: bool,
    /// The indent that ^ Ctrl-D took from this line only.
    kept: Option<Vec<u8>>,
    /// The other lines of a block that get the same text.
    block: Option<(Vec<usize>, Edge)>,
    /// The column of a block at which the cursor ends, or None to leave it as it is.
    left: Option<usize>,
    quote: Option<Quote>,
    /// What came after Ctrl-K.
    pair: Option<Pair>,
    /// With digraph, the character that the last key took back.
    erased: Option<Vec<u8>>,
    /// Ctrl-R has asked for a register, or for one whose text goes in as it is.
    register: Option<bool>,
    /// The text of the expression that Ctrl-R asked for goes in as it is.
    pub(crate) plain: bool,
    /// Ctrl-R was typed twice.
    whole: bool,
    /// Ctrl-G was typed, and the next key says what to do.
    going: bool,
    /// Ctrl-\ was typed, and the next key can end the insertion.
    leaving: bool,
    /// Ctrl-G U was typed: an arrow that comes next stays in the change.
    joined: bool,
    /// Such arrows, and after how much of the typed text they came.
    turns: Vec<(usize, Key)>,
    /// Ctrl-G u ended a change, and the keys before it are still a part of what . repeats.
    pub(crate) parted: bool,
    /// Ctrl-X has asked for a kind of completion.
    pub(crate) prefix: Option<Prefix>,
    pub(crate) completion: Option<Completion>,
    /// Where the last completion ended.
    pub(crate) completed: Option<Pos>,
}

/// What a new line starts with where the one before it has a comment.
enum Marks {
    None,
    /// The marks of the comment, with its indent, and the key that ends it.
    Text(Vec<u8>, Option<End>),
    /// Only the indent that the comment has, because it has ended.
    Indent(Vec<u8>),
}

/// A character that replace mode wrote.
struct Replaced {
    /// What was there, or nothing where the line got longer.
    old: Vec<u8>,
    /// How many bytes were written, and how many blanks were put after them.
    length: usize,
    blanks: usize,
}

/// Where a block's text goes on each of its lines.
#[derive(Clone, Copy)]
pub(crate) enum Edge {
    /// A display column. Shorter lines are skipped.
    Column(usize),
    /// A display column. Shorter lines get spaces up to it.
    Padded(usize),
    /// The end of the line.
    End,
}

/// A character given by its number after Ctrl-V.
#[derive(Default)]
pub(crate) struct Quote {
    radix: u32,
    value: u32,
    /// How many digits came, and the most that can.
    digits: usize,
    most: usize,
    /// The bytes typed so far, for the last row.
    pub(crate) typed: Vec<u8>,
}

impl Quote {
    /// Take a key. Returns whether it is a part of the number.
    pub(crate) fn digit(&mut self, b: u8) -> bool {
        // A letter gives the base, also after digits, whose value stays.
        let base = match b {
            b'x' | b'X' => Some((16, 2)),
            b'u' => Some((16, 4)),
            b'U' => Some((16, 8)),
            b'o' | b'O' => Some((8, 3)),
            b'0'..=b'9' if self.radix == 0 => Some((10, 3)),
            _ => None,
        };
        match base {
            Some(base) if self.radix == 0 || self.given() => (self.radix, self.most) = base,
            None if self.radix > 0 => {}
            _ => return false,
        }
        if let Some(digit) = char::from(b).to_digit(self.radix) {
            let value = self.value.saturating_mul(self.radix).saturating_add(digit);
            // Measured: a decimal or an octal number is at most 255.
            self.value = match self.radix {
                16 => value,
                _ => value.min(255),
            };
            self.digits += 1;
        } else if base.is_none() {
            return false;
        }
        self.typed.push(b);
        true
    }
    pub(crate) fn full(&self) -> bool {
        self.most > 0 && self.digits >= self.most
    }
    /// Whether there is a number to insert.
    pub(crate) fn given(&self) -> bool {
        self.digits > 0
    }
    pub(crate) fn text(&self) -> Result<Vec<u8>> {
        let c = char::from_u32(self.value).ok_or("No such character")?;
        // A line cannot hold a newline. As in Vim, it stands for a NUL.
        let c = if c == '\n' { '\0' } else { c };
        Ok(c.to_string().into_bytes())
    }
}

/// The text that a key is after Ctrl-V.
pub(crate) fn plain_key<'a>(key: &Key, character: &'a [u8]) -> Option<&'a [u8]> {
    Some(match key {
        Key::Byte(10) => b"\0",
        Key::Byte(_) => character,
        Key::Escape => &[ESCAPE],
        Key::Enter => b"\r",
        Key::Backspace => b"\x7f",
        _ => return None,
    })
}

impl Insertion {
    /// Whether the next key is data, and not a command or a mapping.
    /// Whether the next key is the name of a register.
    pub(crate) fn names_register(&self) -> bool {
        self.register.is_some()
    }
    pub(crate) fn quoting(&self) -> bool {
        let asked = self.quote.is_some() || self.pair.is_some() || self.register.is_some();
        asked || self.going || self.leaving
    }
    /// The keys that wait for the next one: Ctrl-V, Ctrl-R, or Ctrl-K and a character. Vim
    /// does not show Ctrl-G.
    pub(crate) fn waiting(&self) -> Vec<Key> {
        if let Some(pair) = &self.pair {
            return pair.keys();
        }
        if let Some(quote) = &self.quote {
            let typed = quote.typed.iter().copied();
            return [22].into_iter().chain(typed).map(Key::Byte).collect();
        }
        self.register.iter().map(|_| Key::Byte(18)).collect()
    }
    /// What the screen shows at the cursor while a key is to come.
    pub(crate) fn sign(&self) -> Option<&[u8]> {
        let quote = self.quote.as_ref().map(|_| &b"^"[..]);
        let register = self.register.map(|_| &b"\""[..]);
        self.pair.as_ref().map(Pair::sign).or(quote).or(register)
    }
    pub(crate) fn replacing(&self) -> bool {
        self.replace
    }
    pub(crate) fn over_cells(&self) -> bool {
        self.cells
    }
    /// What the last characters of replace mode wrote over.
    pub(crate) fn covered(&self, count: usize) -> Vec<u8> {
        let from = self.replaced.len().saturating_sub(count);
        let taken = self.replaced[from..].iter().map(|one| &one.old[..]);
        taken.collect::<Vec<_>>().concat()
    }
    /// Forget typed text that was erased.
    fn forget(&mut self, mut erased: &[u8]) {
        while !erased.is_empty() {
            let (rest, character) = erased.split_at(prev(erased, erased.len()));
            if !self.typed.ends_with(character) {
                break;
            }
            self.typed.truncate(self.typed.len() - character.len());
            erased = rest;
        }
    }
}

impl Visual {
    /// Whether the insertion has text.
    pub(crate) fn has_typed(&self) -> bool {
        !self.insertion.typed.is_empty()
    }
    /// Start an insertion that Escape repeats up to `copies` times.
    pub(crate) fn begin(&mut self, copies: usize, open: bool) {
        self.anchor = None;
        if let Some(saved) = &mut self.watched {
            saved.2 = self.pos.col;
        }
        self.insertion = Insertion {
            last: std::mem::take(&mut self.insertion.last),
            start: self.pos,
            copies,
            open,
            indented: self.insertion.indented,
            closes: self.insertion.closes.take(),
            long: self.editor.formats(b'l') && self.is_long(self.pos.row),
            ..Insertion::default()
        };
        self.inserting = true;
        self.stand_at_prompt();
        if self.expansion > 0 && self.editor.flag("showmode") && self.message_rows() == 1 {
            // The mode takes the message line, though it is gone before the screen shows it.
            self.unsay();
        }
    }

    /// Insert at the cursor's line, and with Escape in the other lines of a block.
    pub(crate) fn begin_block(
        &mut self,
        rows: Vec<usize>,
        edge: Edge,
        left: Option<usize>,
    ) -> Result<()> {
        if let Some(&row) = rows.first() {
            let col = self.edge(row, edge)?.unwrap_or(0);
            self.pos = Pos::new(row, col);
        }
        self.begin(1, false);
        self.insertion.block = Some((rows, edge));
        self.insertion.left = left;
        Ok(())
    }

    /// The offset of a block's edge in a line, which gets the spaces that it needs. A tab
    /// that lies across the edge is split into spaces.
    fn edge(&mut self, row: usize, edge: Edge) -> Result<Option<usize>> {
        let line = self.line(row);
        let (column, pad) = match edge {
            Edge::End => return Ok(Some(line.len())),
            Edge::Column(column) => (column, false),
            Edge::Padded(column) => (column, true),
        };
        let (at, short) = self.columns().reach(line, column);
        if short == 0 {
            return Ok(Some(at));
        }
        let rest = match line[at..].strip_prefix(b"\t") {
            Some(rest) => {
                let start = column - short;
                let width = self.columns().width(&line[..=at]) - start;
                [vec![b' '; width - short].as_slice(), rest].concat()
            }
            None if !pad => return Ok((at < line.len()).then_some(at)),
            // A wide character moves on whole.
            None => line[at..].to_vec(),
        };
        let text = [&line[..at], &vec![b' '; short], &rest].concat();
        self.editor.buffer.edit(row - 1, 1, vec![text.into()])?;
        Ok(Some(at + short))
    }

    /// The commands that start an insertion.
    pub(crate) fn insert_command(&mut self, keys: Keys, n: usize) -> Result<()> {
        // Measured: a closed fold stays closed, with the new line next to it.
        match keys {
            (0, b'o') => self.pos.row = self.editor.fold_end(self.pos.row),
            (0, b'O') => self.pos.row = self.editor.fold_start(self.pos.row),
            _ => {}
        }
        let line = self.line(self.pos.row);
        match keys {
            (b'g', b'I') => self.pos.col = 0,
            (b'g', b'i') => {
                if let Ok((row, col)) = self.editor.buffer.marked(b'^') {
                    self.pos = self.clamp(Pos::new(row, col), true);
                }
            }
            (_, b'a') => self.pos.col = next(line, self.pos.col),
            (_, b'A') => self.pos.col = line.len(),
            (_, b'I') => {
                let blanks = line.iter().take_while(|b| blank(b)).count();
                self.pos.col = blanks;
            }
            (_, b'o' | b'O') => self.open_line(keys.1 == b'o')?,
            _ => (),
        }
        if !matches!(keys, (0, b'o' | b'O')) {
            self.set_place(self.pos);
        }
        self.editor.show_line(self.pos.row);
        self.begin(n, matches!(keys, (0, b'o' | b'O')));
        if keys.1 == b'R' {
            self.insertion.replace = true;
            self.insertion.cells = keys.0 == b'g';
        }
        Ok(())
    }

    /// Whether a line has more columns than textwidth lets it have.
    fn is_long(&self, row: usize) -> bool {
        let width = self.editor.num("textwidth");
        width > 0 && self.columns().width(self.line(row)) > width
    }

    /// The marks of a comment that a new line gets below a line, or above it. The second is an
    /// indent where a comment has ended.
    fn comment_after(&mut self, row: usize, text: &[u8], above: bool) -> Marks {
        let comments = self.editor.comments();
        let indents = self.indents();
        let Some(leader) = comments.leader(text, above) else {
            // Measured: only with cindent does a comment after a statement go on.
            let trailing = self.indents_code() && !self.editor.formats(b'/');
            let leader = comments.trailing(text, true).filter(|_| trailing && !above);
            return leader.map_or(Marks::None, |leader| {
                let blanks = self.columns().width(&text[..leader.at]);
                let marks = &text[leader.at..leader.bytes];
                Marks::Text([&self.editor.gap(0, blanks)[..], marks].concat(), None)
            });
        };
        match comments.after(text, &leader, above, indents) {
            After::Nothing => Marks::None,
            After::Marks(marks, end) => Marks::Text(marks, end),
            After::Ended(start) => {
                let starts = |line: &[u8]| {
                    let blanks = line.iter().take_while(|b| blank(b)).count();
                    line[blanks..].starts_with(&start).then_some(blanks)
                };
                let mut rows = (1..=row).rev().take(1000);
                match rows.find_map(|row| Some(self.line(row)[..starts(self.line(row))?].to_vec()))
                {
                    Some(indent) if indents && !self.indents_code() => Marks::Indent(indent),
                    _ => Marks::None,
                }
            }
        }
    }

    fn open_line(&mut self, below: bool) -> Result<()> {
        if self.editor.buffer.is_empty() {
            // A text without lines shows an empty one, which stays.
            self.editor.buffer.edit(0, 0, vec![Text::from(&b""[..])])?;
        }
        let row = self.pos.row;
        let line = self.line(row);
        let blanks = line.iter().take_while(|b| blank(b)).count();
        let mut indent = self.indent_after(line, below);
        if !below && self.smart() && line[blanks..].starts_with(b"}") {
            // The new line is inside the block that ends here.
            let width = self.columns().width(&indent);
            indent = self.editor.gap(0, width + self.editor.shift_width());
        }
        let mut marks = false;
        if self.editor.formats(b'o') {
            let line = line.to_vec();
            match self.comment_after(row, &line, !below) {
                Marks::Text(text, end) => {
                    self.insertion.closes = end.map(|end| (text.clone(), end));
                    (marks, indent) = (true, text);
                }
                Marks::Indent(blanks) => indent = blanks,
                Marks::None => {}
            }
        }
        let at = row - usize::from(!below);
        self.pos = Pos::new(at + 1, indent.len());
        self.insertion.indented = !indent.is_empty();
        self.editor.buffer.edit(at, 0, vec![indent.into()])?;
        self.enter_change(self.pos);
        if marks {
            return Ok(());
        }
        self.indent_opened(below, false)
    }

    /// The blanks that autoindent keeps from a line.
    pub(crate) fn indent_of(&self, row: usize) -> Vec<u8> {
        self.indent_after(self.line(row), false)
    }

    fn smart(&self) -> bool {
        !self.editor.is_lisp()
            && self.editor.flag("smartindent")
            && !self.indents_code()
            && !self.indents_own()
    }

    /// Whether a new line starts with the indent of the one it comes from.
    fn indents(&self) -> bool {
        let names = ["autoindent", "smartindent", "cindent"];
        names.iter().any(|name| self.editor.flag(name))
    }

    /// The indent of a new line next to this text, and with `below` after it.
    fn indent_after(&self, line: &[u8], below: bool) -> Vec<u8> {
        // With cindent, cinkeys says whether a new line has an indent.
        if !self.indents() || self.indents_code() || self.indents_lisp() {
            return vec![];
        }
        let blanks = line.iter().take_while(|b| blank(b)).count();
        let mut width = self.columns().width(&line[..blanks]);
        if self.smart() && below {
            // Vim's reference manual, smartindent and cinwords.
            let text = line[blanks..].trim_ascii_end();
            let start = text.iter().take_while(|&&b| word(b)).count();
            let keywords: [&[u8]; 6] = [b"if", b"else", b"while", b"do", b"for", b"switch"];
            if text.ends_with(b"{") || keywords.contains(&&text[..start]) {
                width += self.editor.shift_width();
            }
        }
        match self.editor.flag("copyindent") {
            true => self.editor.copied_indent(line, width),
            false => self.editor.gap(0, width),
        }
    }

    /// Return from the command that Ctrl-O asked for.
    pub(crate) fn resume_insertion(&mut self) {
        self.insertion.stays = false;
        if let Some(end) = self.insertion.once.take() {
            // After the end of a line, the insertion goes on after its last character.
            let line = self.line(self.pos.row);
            let last = self.pos.col == prev(line, line.len());
            let same = end == Some(self.pos.row) && !self.moved;
            // Measured: it stays where it was when the command took what came after it.
            let (from, revision) = self.insertion.from;
            let cut = revision != self.editor.buffer.revision()
                && (from.row, from.col) == (self.pos.row, line.len());
            if last && (same || cut || self.goal == Some(usize::MAX)) {
                self.pos.col = line.len();
            }
        }
        if self.typed && self.editor.flag("showmode") && self.message_rows() == 1 {
            // The mode takes the place of the command that was typed.
            self.unsay();
        }
        if self.splits {
            self.editor.buffer.settle();
        }
        self.begin_again();
        self.insertion.goes_on = true;
    }

    /// Start another insertion of the same kind.
    fn begin_again(&mut self) {
        let (replace, cells) = (self.insertion.replace, self.insertion.cells);
        self.begin(1, false);
        (self.insertion.replace, self.insertion.cells) = (replace, cells);
        let keys: &[u8] = match (replace, cells) {
            (_, true) => b"gR",
            (true, _) => b"R",
            _ => b"i",
        };
        self.keys = keys.iter().copied().map(Key::Byte).collect();
    }

    /// End the change so far, because the cursor goes somewhere else: what is typed there is
    /// another one. The keys so far, without the one that moves it, are what a dot repeats.
    pub(crate) fn leave_off(&mut self) {
        // Measured: Ctrl-U and Ctrl-W stop at the leftmost place where text was typed, in any line.
        let (start, before) = (self.insertion.start, self.insertion.before);
        let typed = !self.insertion.typed.is_empty() || self.insertion.retyped;
        let first = typed && before.is_none_or(|before| start.col <= before.col);
        let before = if first { Some(start) } else { before };
        if !self.insertion.typed.is_empty() {
            self.insertion.last.clone_from(&self.insertion.typed);
        }
        self.keys.push(Key::Escape);
        self.remember_change();
        if self.splits {
            // Measured: a key of a mapping that moves the cursor ends the change too.
            self.editor.buffer.settle();
        }
        self.begin_again();
        (self.insertion.before, self.insertion.goes_on) = (before, true);
    }

    /// Go on with the insertion at a place, after it was left off. It can be in another text.
    pub(crate) fn go_on_at(&mut self, there: Pos) {
        self.pos = there;
        self.insertion.moved_to(there);
        // The indent that is here was not put here for this insertion.
        (self.insertion.indented, self.insertion.closes) = (false, None);
        self.insertion.long = self.editor.formats(b'l') && self.is_long(there.row);
        self.place();
    }

    /// Take the insertion to another place in the text, as a cursor key and the mouse do.
    pub(crate) fn go_on_from(&mut self, there: Pos) -> Result<()> {
        if there.row != self.pos.row {
            // Measured: a line that got nothing but its indent loses that.
            self.trim_indent()?;
        }
        self.leave_off();
        self.go_on_at(there);
        Ok(())
    }

    /// Stop waiting for the key after Ctrl-V, Ctrl-K, Ctrl-R, or Ctrl-G, as if it was not typed.
    pub(crate) fn stop_quoting(&mut self) {
        let insertion = &mut self.insertion;
        (insertion.quote, insertion.pair, insertion.register) = (None, None, None);
        (insertion.going, insertion.leaving) = (false, false);
        self.keys.truncate(insertion.asked);
    }

    /// Run one command, as after Ctrl-O.
    pub(crate) fn pause_for_command(&mut self) -> Result<()> {
        let key = Key::Byte(15);
        self.keys.push(key.clone());
        self.input_key(key, &[])?;
        self.remember_change();
        self.keys.clear();
        self.place();
        Ok(())
    }

    /// Take a key of insert or replace mode.
    pub(crate) fn input_key(&mut self, key: Key, character: &[u8]) -> Result<()> {
        self.take_input(key, character)?;
        if self.inserting {
            self.stand_at_prompt();
        }
        Ok(())
    }
    fn take_input(&mut self, key: Key, character: &[u8]) -> Result<()> {
        if self.changes(&key) {
            if let Err(why) = self.editor.modifiable() {
                self.insertion.register = None;
                (self.insertion.quote, self.insertion.pair) = (None, None);
                return self.refuse(why);
            }
        }
        if self.insertion.quoting() {
            return self.quoted_key(key, character);
        }
        self.insertion.asked = self.keys.len().saturating_sub(1);
        if self.completion_key(&key, character)? {
            self.goal = None;
            return Ok(());
        }
        if self.indent_for(&key, true)? {
            return Ok(());
        }
        if key == Key::Byte(3) && self.interrupt_prompt() {
            return Ok(());
        }
        let erased = self.insertion.erased.take();
        let joined = std::mem::take(&mut self.insertion.joined);
        let p = self.pos;
        let line = self.line(p.row);
        if key == Key::Backspace && self.editor.flag("digraph") {
            let before = line[prev(line, p.col)..p.col].to_vec();
            self.insertion.erased = Some(before).filter(|text| !text.is_empty());
        }
        let line = self.line(p.row);
        match key {
            Key::Escape | Key::Byte(3) => {
                self.fire_unseen("InsertLeavePre");
                self.end_insertion(key == Key::Escape)?;
                self.pos.col = prev(self.line(self.pos.row), self.pos.col);
            }
            // Ctrl-O
            Key::Byte(15) => {
                // Measured: a count is forgotten then.
                self.insertion.copies = 1;
                self.fire_unseen("InsertLeavePre");
                self.end_insertion(true)?;
                let line = self.line(self.pos.row);
                let past = self.pos.col > 0 && self.pos.col == line.len();
                self.insertion.from = (self.pos, self.editor.buffer.revision());
                if self.splits {
                    self.remember_change();
                    self.editor.buffer.settle();
                }
                let line = self.line(self.pos.row);
                if past {
                    self.pos.col = prev(line, self.pos.col);
                }
                self.insertion.once = Some(past.then_some(self.pos.row));
                self.keys.pop();
                self.keys.push(Key::Escape);
            }
            // Ctrl-V and Ctrl-Q
            Key::Byte(22 | 17) => self.insertion.quote = Some(Quote::default()),
            // Ctrl-R
            Key::Byte(18) => self.insertion.register = Some(false),
            // Ctrl-A, and Ctrl-@ which also ends the insertion
            Key::Byte(b @ (0 | 1)) => {
                if self.insertion.last.is_empty() {
                    // Measured: the name of the mode takes the place of the error.
                    self.alert = self.editor.flag("errorbells");
                    return Ok(());
                }
                let last = self.insertion.last.clone();
                self.type_text(&last)?;
                if b == 0 {
                    self.input_key(Key::Escape, &[])?;
                }
            }
            // Ctrl-E and Ctrl-Y copy the character below or above.
            Key::Byte(b @ (5 | 25)) => {
                let row = if b == 5 { p.row + 1 } else { p.row - 1 };
                let other = self.editor.buffer.line(row).unwrap_or_default();
                let columns = self.columns();
                let (at, _) = columns.reach(other, columns.width(&line[..p.col]));
                if at < other.len() {
                    let text = other[at..next(other, at)].to_vec();
                    self.insertion.indented = false;
                    self.wrap(&text)?;
                    self.type_plain(&text)?;
                }
            }
            Key::Byte(23) if self.editor.prompt_text().is_some() => {
                return self.leave_prompt_text()
            }
            // Ctrl-U and Ctrl-W
            Key::Byte(b @ (21 | 23)) => self.erase_back(b == 23)?,
            Key::Byte(b @ (4 | 20)) => {
                self.indent_line(b == 20)?;
                self.insertion.shifted = true;
            }
            // Ctrl-] completes an abbreviation.
            Key::Byte(29) => self.abbreviate()?,
            // Ctrl-K
            Key::Byte(11) => self.insertion.pair = Some(Pair::default()),
            // Ctrl-G
            Key::Byte(7) => self.insertion.going = true,
            Key::Byte(LEAVE) => self.insertion.leaving = true,
            // Ctrl-^ turns the mappings of a language on and off.
            Key::Byte(30) => {
                self.keys.pop();
                self.editor.turn_language(false);
            }
            Key::Byte(b) => {
                if !word(b) {
                    self.abbreviate()?;
                }
                if b.is_ascii_control() && b != b'\t' && self.editor.flag("beautify") {
                    return Ok(());
                }
                if let Some(text) = erased.and_then(|a| self.after_erased(&a, character)) {
                    return self.type_plain(&text);
                }
                self.type_character(character)?;
                self.indent_for(&key, false)?;
                let closes = || {
                    let pairs = pairs(self.editor.value("matchpairs")).unwrap_or_default();
                    pairs.iter().any(|pair| pair.1 == character)
                };
                if self.editor.flag("showmatch") && closes() {
                    let after = self.pos;
                    self.pos.col = prev(self.line(after.row), after.col);
                    self.show_match = self.motion((0, b'%'), 0, None).ok().map(|m| m.0);
                    self.pos = after;
                }
            }
            Key::Enter => {
                self.abbreviate()?;
                self.new_line()?;
            }
            Key::Paste(data) => self.paste(&data)?,
            Key::Backspace => self.backspace()?,
            Key::Delete if p.col < line.len() => {
                self.erase(p, Pos::new(p.row, next(line, p.col)))?;
                // The blanks that gR put after its last character come first.
                if let Some(last) = self.insertion.replaced.last_mut() {
                    last.blanks = last.blanks.saturating_sub(1);
                }
            }
            Key::Delete if p.row < self.end() => self.erase(p, Pos::new(p.row + 1, 0))?,
            Key::Insert => {
                self.editor.insert_kind = if self.insertion.replace { "i" } else { "r" };
                self.fire_unseen("InsertChange");
                self.insertion.replace = !self.insertion.replace;
                self.insertion.cells = false;
            }
            Key::Left | Key::Right | Key::Home | Key::End => {
                let edge = match key {
                    Key::Left if p.col == 0 && self.wraps(b'[') => p.row > 1,
                    Key::Right if p.col == line.len() && self.wraps(b']') => p.row < self.end(),
                    _ => false,
                };
                if edge {
                    self.keys.pop();
                    self.leave_off();
                    self.go_on_at(match key {
                        Key::Left => Pos::new(p.row - 1, self.line(p.row - 1).len()),
                        _ => Pos::new(p.row + 1, 0),
                    });
                    self.goal = None;
                    return Ok(());
                }
                let col = match key {
                    Key::Left => prev(line, p.col),
                    Key::Right => next(line, p.col),
                    Key::Home => 0,
                    _ => line.len(),
                };
                self.keys.pop();
                if col == p.col && matches!(key, Key::Left | Key::Right) {
                    return Ok(());
                }
                if joined && matches!(key, Key::Left | Key::Right) {
                    self.pos.col = col;
                    self.insertion
                        .turns
                        .push((self.insertion.typed.len(), key.clone()));
                    self.keys.push(key);
                } else {
                    self.go_on_from(Pos::new(p.row, col))?;
                }
                self.goal = None;
            }
            Key::Up | Key::Down | Key::PageUp | Key::PageDown => {
                let rows = self.rows_of(p.row);
                let goal = match self.goal {
                    Some(goal) => goal,
                    None => rows.place(line, p.col).start,
                };
                let last = match key {
                    Key::Up => 1,
                    Key::Down => self.end(),
                    Key::PageUp if self.top == 1 => p.row,
                    _ => 0,
                };
                self.keys.pop();
                if p.row == last {
                    return Ok(());
                }
                let row = match key {
                    Key::Up => p.row.saturating_sub(1).max(1),
                    Key::Down => (p.row + 1).min(self.end()),
                    _ => {
                        let page = if key == Key::PageUp { 2 } else { 6 };
                        // Where there is no page more, the insertion goes on. Measured: the
                        // indent stays.
                        self.leave_off();
                        let there = self.scroll_screen(page, 1).unwrap_or(p);
                        self.go_on_at(there);
                        self.goal = None;
                        return Ok(());
                    }
                };
                let line = self.line(row);
                let col = match rows.place(line, line.len()).start > goal {
                    true => rows.at_column(line, goal),
                    false => line.len(),
                };
                self.go_on_from(Pos::new(row, col))?;
                self.goal = Some(goal);
                return Ok(());
            }
            Key::Modified(base, bits) => {
                let end = Pos::new(self.end(), self.line(self.end()).len());
                let there = match *base {
                    Key::Left => self.motion((0, b'b'), 1, None).map(|found| found.0),
                    // After the last word is the end of the text.
                    Key::Right => Ok(self.seek_word(p, false, false, false).unwrap_or(end)),
                    Key::Home if bits == 4 => Ok(Pos::new(1, 0)),
                    Key::End if bits == 4 => Ok(end),
                    Key::Home => Ok(Pos::new(p.row, 0)),
                    Key::End => Ok(Pos::new(p.row, self.line(p.row).len())),
                    _ => Ok(p),
                };
                let back = matches!(*base, Key::Left | Key::Home);
                self.keys.pop();
                if let Some(there) = there
                    .ok()
                    .filter(|&there| (there < p) == back && there != p)
                {
                    if matches!(*base, Key::Left | Key::Right) {
                        // Measured: the indent stays then.
                        self.leave_off();
                        self.go_on_at(there);
                    } else {
                        self.go_on_from(there)?;
                    }
                }
            }
            _ => (),
        }
        self.goal = None;
        Ok(())
    }

    /// Whether a key can change the text, and does not only move the cursor, end the
    /// insertion, or ask for another key.
    fn changes(&self, key: &Key) -> bool {
        if self.insertion.quoting() {
            return !self.insertion.going && !self.insertion.leaving;
        }
        // Ctrl-C, Ctrl-G, Ctrl-K, Ctrl-O, Ctrl-Q, Ctrl-R, Ctrl-V, Ctrl-\, and Ctrl-^
        !matches!(
            key,
            Key::Escape
                | Key::Byte(3 | 7 | 11 | 15 | 17 | 18 | 22 | LEAVE | 30)
                | Key::Insert
                | Key::Left
                | Key::Right
                | Key::Up
                | Key::Down
                | Key::Home
                | Key::End
                | Key::PageUp
                | Key::PageDown
                | Key::Modified(..)
        )
    }

    /// Say why a key does nothing, and stay in insert mode.
    pub(crate) fn refuse(&mut self, why: &str) -> Result<()> {
        let why = self.editor.explain(why);
        self.say(why);
        self.alert = self.editor.flag("errorbells");
        Ok(())
    }

    /// A key after Ctrl-G. One that means nothing is dropped, and so is Escape.
    fn go_key(&mut self, key: &Key) -> Result<()> {
        match key {
            // The text before and after is undone apart, and . types all of it.
            Key::Byte(b'u') => {
                self.keys.truncate(self.keys.len().saturating_sub(2));
                self.insertion.parted |= self.split_change();
            }
            Key::Byte(b'U') => self.insertion.joined = true,
            Key::Byte(b'j' | 10) | Key::Down if self.pos.row < self.end() => {
                return self.go_row(self.pos.row + 1);
            }
            Key::Byte(b'k' | 11) | Key::Up if self.pos.row > 1 => {
                return self.go_row(self.pos.row - 1);
            }
            _ => {}
        }
        Ok(())
    }

    /// Go on in another line, in the column at which the insertion started.
    fn go_row(&mut self, row: usize) -> Result<()> {
        let start = self.insertion.start;
        let rows = self.rows_of(start.row);
        let goal = rows.place(self.line(start.row), start.col).start;
        let (line, rows) = (self.line(row), self.rows_of(row));
        let col = match rows.place(line, line.len()).start > goal {
            true => rows.at_column(line, goal),
            false => line.len(),
        };
        self.keys.truncate(self.keys.len().saturating_sub(2));
        self.go_on_from(Pos::new(row, col))?;
        // Measured: Ctrl-U and Ctrl-W stop here then.
        self.insertion.before = None;
        self.goal = None;
        Ok(())
    }

    /// A key after Ctrl-V, Ctrl-R, Ctrl-G, or Ctrl-K.
    fn quoted_key(&mut self, key: Key, character: &[u8]) -> Result<()> {
        if std::mem::take(&mut self.insertion.going) {
            return self.go_key(&key);
        }
        if std::mem::take(&mut self.insertion.leaving) {
            self.keys.truncate(self.keys.len().saturating_sub(2));
            return match key {
                Key::Byte(14 | 7) => {
                    self.keys.push(Key::Escape);
                    self.input_key(Key::Escape, &[])
                }
                Key::Byte(15) => {
                    self.keys.push(key.clone());
                    self.input_key(key, character)?;
                    self.insertion.stays = true;
                    Ok(())
                }
                _ => Ok(()),
            };
        }
        if let Some(plain) = self.insertion.register.take() {
            let Key::Byte(name) = key else { return Ok(()) };
            // Ctrl-O and Ctrl-P before the name put the text in as it is.
            if matches!(name, 15 | 16 | 18) && !plain {
                self.insertion.register = Some(name != 18);
                self.insertion.whole = name == 18;
                return Ok(());
            }
            let whole = std::mem::take(&mut self.insertion.whole);
            if name == EXPRESSION {
                self.insertion.plain = plain || whole;
                self.outer = None;
                self.asking = Some(EXPRESSION);
                return Ok(());
            }
            if name < b' ' {
                // No register has such a name.
                return Ok(());
            }
            let (lines, shape) = match self.contents(name) {
                Ok(found) => found,
                // Measured: insert mode says nothing of most registers that are empty.
                Err(_) => {
                    let why = match name {
                        b'.' => "No inserted text yet",
                        b':' => "No previous command line",
                        b'#' => "No alternate filename",
                        b'/' => "No previous regular expression",
                        _ => return Ok(()),
                    };
                    return self.refuse(why);
                }
            };
            let mut text = lines.join(&b'\n');
            if shape != RegisterShape::Chars {
                text.push(b'\n');
            }
            let apart = plain && self.insertion.goes_on && self.insertion.typed.is_empty();
            let apart = apart && !self.insertion.retyped && !self.insertion.replace;
            let result = if plain && shape != RegisterShape::Chars {
                // Vim's reference manual, i_CTRL-R_CTRL-O: as with P.
                self.register = Some(name);
                let result = self.put(false, 1, true);
                self.register = None;
                let there = self.pos;
                self.insertion.moved_to(there);
                self.insertion.indented = false;
                result
            } else if plain {
                self.paste(&text)
            } else {
                self.type_text(&text)
            };
            if apart {
                // Measured: where the cursor went somewhere else and nothing was typed yet, this
                // is a change of its own, and what follows is another one. Ctrl-U and Ctrl-W do not
                // stop where it began.
                let before = self.insertion.before;
                self.leave_off();
                self.insertion.before = before;
                self.go_on_at(self.pos);
            }
            return result;
        }
        if let Some(pair) = self.insertion.pair.take() {
            match pair.take(&self.editor, &key, character) {
                Taken::First(pair) => self.insertion.pair = Some(pair),
                Taken::Text(text) => {
                    self.wrap(&text)?;
                    self.type_plain(&text)?;
                }
                Taken::Nothing => {}
            }
            return Ok(());
        }
        let Some(mut quote) = self.insertion.quote.take() else {
            return Ok(());
        };
        if let Key::Byte(b) = key {
            if quote.digit(b) {
                if quote.full() {
                    let text = quote.text()?;
                    self.wrap(&text)?;
                    return self.type_plain(&text);
                }
                self.insertion.quote = Some(quote);
                return Ok(());
            }
        }
        let number = quote.given();
        if number {
            let text = quote.text()?;
            self.wrap(&text)?;
            self.type_plain(&text)?;
        }
        let text: &[u8] = match key {
            // The key that ends a number has its own meaning.
            _ if number => return self.input_key(key, character),
            Key::Paste(data) => return self.paste(&data),
            _ => match plain_key(&key, character) {
                Some(text) => text,
                None => return self.refuse(NO_CHARACTER),
            },
        };
        self.wrap(text)?;
        self.type_plain(text)
    }

    /// Type text as from the keyboard, but without abbreviations.
    pub(crate) fn type_text(&mut self, text: &[u8]) -> Result<()> {
        for (i, unit) in text.unit_indices() {
            if text[i] == b'\n' {
                self.new_line()?;
            } else {
                self.type_character(&text[i..i + unit.width()])?;
            }
        }
        Ok(())
    }

    /// Run the commands for an event in the middle of a key, whose words come with the next
    /// screen.
    pub(crate) fn fire_unseen(&mut self, event: &str) {
        if self.editor.awaits(event) {
            let mut said = Vec::new();
            self.fire(event, &mut said);
            self.unseen.append(&mut said);
        }
    }
    fn type_character(&mut self, character: &[u8]) -> Result<()> {
        if self.editor.awaits("InsertCharPre") && !self.editor.flag("paste") {
            let mut said = Vec::new();
            let mut made = character.to_vec();
            let result = self.run_unseen(|editor| {
                made = editor.typed_as(character, &mut said)?;
                Ok(())
            });
            self.unseen.append(&mut said);
            if let Err(error) = result.or_else(|error| self.editor.keep_thrown(error)) {
                self.complain(error);
            }
            if made != character {
                // Vim's reference manual, InsertCharPre: more than one go in as they are.
                for (at, unit) in made.unit_indices() {
                    self.type_as_is(&made[at..at + unit.width()])?;
                }
                return Ok(());
            }
        }
        self.type_as_is(character)
    }
    fn type_as_is(&mut self, character: &[u8]) -> Result<()> {
        self.smart_indent(character)?;
        self.insertion.indented = false;
        if let Some((marks, end)) = self.insertion.closes.take() {
            let p = self.pos;
            // Measured: the marks have to be all that is before the cursor, in any line.
            let before = self.line(p.row)[..p.col].trim_ascii_end();
            if character == [end.key] && before == marks.trim_ascii_end() {
                // The middle of the comment gives way to its end.
                self.erase(Pos::new(p.row, 0), p)?;
                self.insert(&end.text)?;
                self.insertion.typed.extend_from_slice(character);
                return Ok(());
            }
        }
        if character.first().is_some_and(blank) {
            let line = &self.line(self.pos.row)[..self.pos.col];
            self.insertion.own_indent |= line.iter().all(blank);
        }
        if !character.first().is_some_and(blank) {
            self.wrap(character)?;
        }
        if character == b"\t" {
            let text = self.tab();
            if text != b"\t" {
                // The tabs and spaces before the cursor are put together again.
                let typed = self.insertion.typed.clone();
                self.type_plain(&text)?;
                self.tidy_blanks()?;
                self.insertion.typed = [typed.as_slice(), b"\t"].concat();
                return Ok(());
            }
        }
        self.type_plain(character)
    }

    /// Insert one character, or write over the one at the cursor.
    fn type_plain(&mut self, text: &[u8]) -> Result<()> {
        if self.insertion.replace {
            let mut rest = text;
            while !rest.is_empty() {
                let (character, tail) = rest.split_at(next(rest, 0));
                let p = self.pos;
                let (end, blanks) = match self.insertion.cells {
                    true => self.under_cells(character),
                    false => (next(self.line(p.row), p.col), 0),
                };
                let old = self.line(p.row)[p.col..end].to_vec();
                self.insertion.replaced.push(Replaced {
                    old,
                    length: character.len(),
                    blanks,
                });
                let kept = self.editor.buffer.kept_properties(p.row);
                self.erase(p, Pos::new(p.row, end))?;
                self.entry = Some(p);
                self.insert(&[character, &b" ".repeat(blanks)].concat())?;
                let sizes = [p.col, end - p.col, character.len() + blanks];
                self.editor.buffer.overwrite(p.row, kept, sizes);
                self.pos.col -= blanks;
                rest = tail;
            }
        } else {
            self.insert(text)?;
        }
        self.insertion.typed.extend_from_slice(text);
        Ok(())
    }

    /// Where the text ends that a character takes the columns of, and how many blanks have to
    /// follow it, because it is narrower than the last one of that.
    pub(crate) fn under_cells(&self, character: &[u8]) -> (usize, usize) {
        let line = self.line(self.pos.row);
        let columns = self.columns();
        let before = &line[..self.pos.col];
        let from = columns.width(before);
        let to = columns.width(&[before, character].concat());
        let (mut end, mut col) = (self.pos.col, from);
        if to == from && end < line.len() && line[end] != b'\t' {
            // Measured: one that combines with the character before it writes over one too.
            return (next(line, end), 0);
        }
        while end < line.len() && col < to {
            let after = next(line, end);
            col = columns.width_from(&line[end..after], col);
            if col > to && line[end] == b'\t' {
                // A tab gets narrower, and what comes after it stays.
                return (end, 0);
            }
            end = after;
        }
        (end, col.saturating_sub(to))
    }

    /// What a Tab adds at the cursor.
    fn tab(&self) -> Vec<u8> {
        let line = &self.line(self.pos.row)[..self.pos.col];
        let stops = self.tab_stops(line);
        let column = self.columns().width(line);
        if stops == self.editor.stops() && !self.editor.flag("expandtab") {
            b"\t".to_vec()
        } else {
            vec![b' '; stops.after(column) - column]
        }
    }

    /// The places that a Tab after this text goes to.
    fn tab_stops(&self, before: &[u8]) -> Stops {
        if self.editor.flag("smarttab") && before.iter().all(blank) {
            return self.editor.shift_stops();
        }
        let soft = self.editor.soft_stops();
        soft.unwrap_or_else(|| self.editor.stops())
    }

    /// Without expandtab, use tabs for the blanks before the cursor.
    fn tidy_blanks(&mut self) -> Result<()> {
        if self.editor.flag("expandtab") || self.insertion.replace {
            return Ok(());
        }
        let p = self.pos;
        let line = self.line(p.row);
        let start = p.col - line[..p.col].iter().rev().take_while(|b| blank(b)).count();
        let columns = self.columns();
        let from = columns.width(&line[..start]);
        let to = columns.width(&line[..p.col]);
        let blanks = self.editor.gap(from, to - from);
        self.erase(Pos::new(p.row, start), p)?;
        self.insert(&blanks)
    }

    /// With smartindent, a closing brace that starts a line goes under the line of its
    /// opening brace, and # to the first column. Measured: only as the first key of a new line.
    fn smart_indent(&mut self, character: &[u8]) -> Result<()> {
        let p = self.pos;
        let line = self.line(p.row);
        let typed = &self.insertion.typed;
        if !self.smart()
            || !self.insertion.indented
            || self.insertion.shifted
            || !(typed.is_empty() || typed.ends_with(b"\n"))
            || !matches!(character, b"}" | b"#")
            || p.col == 0
            || !line[..p.col].iter().all(blank)
        {
            return Ok(());
        }
        let indent = if character == b"#" {
            vec![]
        } else {
            match self.unmatched(p, b'{', true, 1, false) {
                Some(open) => self.indent_after(self.line(open.row), false),
                None => {
                    let width = self.columns().width(&line[..p.col]);
                    let steps = self.editor.shift_stops();
                    self.editor.gap(0, steps.back(width.saturating_sub(1)))
                }
            }
        };
        self.erase(Pos::new(p.row, 0), p)?;
        self.insert(&indent)
    }

    /// Go on to a new line before a character that would pass the margin.
    fn wrap(&mut self, character: &[u8]) -> Result<()> {
        if self.insertion.replace && self.pos.col < self.line(self.pos.row).len() {
            // Writing over a line does not make it longer.
            return Ok(());
        }
        let margin = self.editor.num("wrapmargin");
        let limit = match self.editor.num("textwidth") {
            0 if margin == 0 || self.width() <= margin => return Ok(()),
            0 => self.width() - margin,
            width => width,
        };
        if self.insertion.long && self.pos.row == self.insertion.start.row {
            return Ok(());
        }
        loop {
            let p = self.pos;
            let line = self.line(p.row);
            let columns = self.columns();
            let typed = columns.width(character);
            if columns.width(&line[..p.col]) + typed <= limit {
                return Ok(());
            }
            let comments = self.editor.comments();
            let leader = comments.leader(line, false).or_else(|| {
                let trailing = self.indents_code() && !self.editor.formats(b'/');
                comments.trailing(line, true).filter(|_| trailing)
            });
            // Vim's reference manual, fo-table.
            let marks = leader.as_ref().filter(|leader| leader.bytes <= p.col);
            let wanted = if marks.is_some() && self.editor.formats(b'c') {
                b'c'
            } else {
                b't'
            };
            if !self.editor.formats(wanted) {
                return Ok(());
            }
            let marks = marks.filter(|_| wanted == b'c').map(|leader| leader.bytes);
            // The last blanks that start within the limit, or else the first after it.
            let indent = line.iter().take_while(|b| blank(b)).count();
            let text = marks.unwrap_or(indent);
            let item = match self.editor.formats(b'n') {
                true => numbered(line, text).filter(|&at| at <= p.col),
                false => None,
            };
            let lone = self.editor.formats(b'1');
            // Only a blank of this insertion counts.
            let given = self.editor.formats(b'v');
            let sentences = self.editor.formats(b'p');
            let mut found = None;
            // The column of a place in the line, which is read once.
            let (mut col, mut measured) = (0, 0);
            for (i, b) in line[..p.col].iter().enumerate().skip(item.unwrap_or(text)) {
                if !blank(b) || i > 0 && blank(&line[i - 1]) {
                    continue;
                }
                let start = self.insertion.start;
                if given && (p.row, i) < (start.row, start.col) {
                    continue;
                }
                if sentences && ends_short(&line[..i], &line[i..p.col]) {
                    continue;
                }
                let letter = prev(line, i);
                if lone && (letter <= text || blank(&line[letter - 1])) {
                    // A word of one letter goes with the word after it.
                    continue;
                }
                col = columns.width_from(&line[measured..i], col);
                measured = i;
                let fits = col <= limit;
                if fits || found.is_none() {
                    found = Some(i);
                }
            }
            let Some(at) = found else { return Ok(()) };
            let mut after = at + line[at..].iter().take_while(|b| blank(b)).count();
            if !self.indents() && marks.is_none() {
                after = after.min(p.col);
            }
            let mut indent = self.indent_after(&line[..at], true);
            let head = line[..at].to_vec();
            if marks.is_some() {
                if let Marks::Text(text, _) = self.comment_after(p.row, &head, false) {
                    indent = text;
                }
            }
            if let Some(item) = item {
                let blanks = columns.width(&head[..item]);
                let from = columns.width(&indent);
                indent.extend(vec![b' '; blanks.saturating_sub(from)]);
            }
            let line = self.line(p.row);
            let tail = [indent.as_slice(), &line[after..]].concat();
            // A blank at the end of a line says that the paragraph goes on.
            let ends = match self.editor.formats(b'w') {
                true => after,
                false => at,
            };
            let head = Text::from(&line[..ends]);
            let col = p.col.saturating_sub(after) + indent.len();
            self.editor
                .buffer
                .edit(p.row - 1, 1, vec![head, tail.into()])?;
            self.pos = Pos::new(p.row + 1, col);
            if marks.is_none() {
                self.indent_opened(true, false)?;
            }
        }
    }

    pub(crate) fn new_line(&mut self) -> Result<()> {
        if self.editor.prompt_text().is_some() {
            return self.answer_prompt();
        }
        let p = self.pos;
        let indented = std::mem::take(&mut self.insertion.indented);
        let kept = self.insertion.kept.take();
        self.insertion.closes = None;
        let line = self.line(p.row);
        let (mut head, mut tail) = (&line[..p.col], &line[p.col..]);
        let brace = tail.trim_ascii_start().starts_with(b"{");
        let mut indent = self.indent_after(head, !brace || head.trim_ascii_end().ends_with(b"{"));
        if let Some(kept) = kept {
            indent = kept;
        }
        let mut marks = false;
        if self.editor.formats(b'r') && !self.insertion.cells {
            let text = head.to_vec();
            match self.comment_after(p.row, &text, false) {
                Marks::Text(text, end) => {
                    self.insertion.closes = end.map(|end| (text.clone(), end));
                    (marks, indent) = (true, text);
                }
                Marks::Indent(blanks) => indent = blanks,
                Marks::None => {}
            }
            let line = self.line(p.row);
            (head, tail) = (&line[..p.col], &line[p.col..]);
        }
        if indented && head.iter().all(blank) {
            head = b"";
        } else if indented {
            // The line has only the marks of a comment, which need no blanks after them.
            head = &head[..head.len() - head.iter().rev().take_while(|b| blank(b)).count()];
        }
        if self.insertion.cells {
            // The rest of the line is written over, and then the next line.
            let head = Text::from(head);
            self.insertion.replaced.clear();
            let lines = if p.row < self.end() { 1 } else { 2 };
            let new = [head, Text::from(&b""[..])];
            self.editor
                .buffer
                .edit(p.row - 1, 1, new[..lines].to_vec())?;
            self.pos = Pos::new(p.row + 1, 0);
            self.insertion.typed.push(b'\n');
            return Ok(());
        }
        if self.indents() || marks {
            tail = &tail[tail.iter().take_while(|b| blank(b)).count()..];
        }
        let lines = vec![
            Text::from(head),
            Text::from([indent.as_slice(), tail].concat()),
        ];
        let old = usize::from(!self.editor.buffer.is_empty());
        self.editor.buffer.edit(p.row - 1, old, lines)?;
        self.enter_change(p);
        self.pos = Pos::new(p.row + 1, indent.len());
        self.insertion.indented = !indent.is_empty();
        self.insertion.shifted = false;
        self.insertion.typed.push(b'\n');
        self.insertion.replaced.clear();
        if marks {
            return Ok(());
        }
        self.indent_opened(true, true)
    }

    /// Type a text in place of the one before the cursor, as it is.
    pub(crate) fn replace_before(&mut self, old: &[u8], new: &[u8]) -> Result<()> {
        if self.insertion.replace {
            for _ in old.units() {
                self.backspace()?;
            }
        } else if !old.is_empty() {
            let start = Pos::new(self.pos.row, self.pos.col - old.len());
            self.erase(start, self.pos)?;
            self.insertion.forget(old);
            self.insertion.start = self.insertion.start.min(start);
        }
        if !new.is_empty() {
            self.insertion.indented = false;
            self.type_plain(new)?;
        }
        Ok(())
    }

    fn backspace(&mut self) -> Result<()> {
        self.insertion.retyped = true;
        let p = self.pos;
        if self.editor.prompt_text().is_some() && p.col <= self.kept_width() {
            return Ok(());
        }
        if self.insertion.replace {
            let line = self.line(p.row);
            let start = Pos::new(p.row, prev(line, p.col));
            if self.insertion.replaced.is_empty() {
                self.pos = start;
                self.insertion.start = self.insertion.start.min(self.pos);
                return Ok(());
            }
            // Those that combine go with their base, and each gives back what it wrote over.
            let erased = line[start.col..p.col].to_vec();
            while self.pos.col > start.col {
                let Some(last) = self.insertion.replaced.pop() else {
                    self.pos = start;
                    break;
                };
                // After Ctrl-G U and an arrow the cursor can be at other text than what was
                // written, and the blanks somewhere else.
                let line = self.line(p.row);
                let after = line[self.pos.col..].iter().take(last.blanks);
                let end = self.pos.col + after.take_while(|&&b| b == b' ').count();
                let mut from = self.pos.col.saturating_sub(last.length);
                while from > start.col && line[from] & 0xc0 == 0x80 {
                    from -= 1;
                }
                let from = Pos::new(p.row, from.max(start.col));
                self.erase(from, Pos::new(p.row, end))?;
                self.insert(&last.old)?;
                self.pos = from;
            }
            self.insertion.forget(&erased);
            return Ok(());
        }
        let line = self.line(p.row);
        if p.col == 0 {
            if p.row > 1 {
                let end = Pos::new(p.row - 1, self.line(p.row - 1).len());
                self.erase(end, p)?;
                self.insertion.forget(b"\n");
            }
        } else {
            let before = &line[..p.col];
            let places = self.tab_stops(before);
            let mut start = prev(line, p.col);
            let mut fill = 0;
            // A space that was typed goes alone.
            let typed = self.insertion.typed.last() == Some(&b' ');
            let stops = self.editor.soft_stops().is_some() && !typed
                || self.editor.flag("smarttab") && before.iter().all(blank);
            if stops && blank(&line[start]) {
                // Back to the place before, which can be inside a tab.
                let columns = self.columns();
                let wanted = places.back(columns.width(before) - 1);
                let blanks = line[..start].iter().rev().take_while(|b| blank(b)).count();
                if columns.width(&line[..start]) > wanted {
                    let near = columns
                        .cells_of(&line[..start])
                        .take_while(|(_, col, _)| *col <= wanted);
                    let near = near.last().map_or(0, |(at, ..)| at);
                    start = near.max(start - blanks);
                }
                fill = wanted.saturating_sub(columns.width(&line[..start]));
            }
            let erased = line[start..p.col].to_vec();
            self.erase(Pos::new(p.row, start), p)?;
            self.insert(&vec![b' '; fill])?;
            if self.insertion.typed.last() == Some(&b'\t') {
                self.insertion.typed.pop();
            } else {
                self.insertion.forget(&erased);
            }
        }
        self.insertion.start = self.insertion.start.min(self.pos);
        Ok(())
    }

    /// Ctrl-W erases the word before the cursor, and Ctrl-U the text typed on the line.
    /// At the place where the insertion started they stop once, and then go on.
    fn erase_back(&mut self, one: bool) -> Result<()> {
        let p = self.pos;
        if p.col <= self.kept_width() {
            return self.backspace();
        }
        self.insertion.retyped |= !self.insertion.typed.is_empty();
        let before = self.insertion.before;
        let before = before.filter(|before| before.col < self.insertion.start.col);
        let start = before.unwrap_or(self.insertion.start);
        let line = self.line(p.row);
        let kept = self.kept_width();
        let limit = if start.row == p.row && start.col < p.col {
            start.col
        } else if !one && self.indents() {
            // The indent of a new line was not typed.
            let blanks = line.iter().take_while(|b| blank(b)).count();
            if blanks < p.col {
                blanks
            } else {
                0
            }
        } else {
            0
        };
        // Measured: with autoindent, Ctrl-U keeps the blanks that were typed at the start too.
        let blanks = line.iter().take_while(|b| blank(b)).count();
        let limit = match !one && self.indents() && start.row == p.row && blanks < p.col {
            true => limit.max(blanks),
            false => limit,
        };
        let limit = limit.max(kept);
        let mut col = limit;
        if one {
            col = p.col;
            while col > limit && blank(&line[col - 1]) {
                col -= 1;
            }
            if col > limit {
                let kind = |col| self.kind(Pos::new(p.row, col), false);
                let last = kind(prev(line, col));
                while col > limit && kind(prev(line, col)) == last {
                    col = prev(line, col);
                }
            }
        }
        if self.insertion.replace {
            while self.pos.col > col {
                self.backspace()?;
            }
            return Ok(());
        }
        let erased = line[col..p.col].to_vec();
        self.erase(Pos::new(p.row, col), p)?;
        self.insertion.forget(&erased);
        self.insertion.start = self.insertion.start.min(self.pos);
        Ok(())
    }

    /// Ctrl-T and Ctrl-D change the indent of the line to a multiple of shiftwidth.
    fn indent_line(&mut self, right: bool) -> Result<()> {
        let p = self.pos;
        let line = self.line(p.row);
        let old = line.iter().take_while(|b| blank(b)).count();
        let columns = self.columns();
        let width = columns.width(&line[..old]);
        let steps = self.editor.shift_stops();
        // "0" or "^" before Ctrl-D takes all of the indent.
        let mark = !right
            && p.col == old + 1
            && matches!(line[old], b'0' | b'^')
            && self.insertion.typed.last() == Some(&line[old]);
        let kept = (mark && line[old] == b'^').then(|| line[..old].to_vec());
        let width = match right {
            true => steps.after(width),
            false if mark || width == 0 => 0,
            false => steps.back(width - 1),
        };
        let rest = old + usize::from(mark);
        let mut indent = self.editor.indent(line, width);
        let mut at = indent.len();
        if p.col < old {
            // Inside the indent the cursor moves as far as the text does.
            let before = columns.width(&line[..p.col]);
            let now = (before + width).saturating_sub(columns.width(&line[..old]));
            let head = self.editor.gap(0, now);
            at = head.len();
            indent = [head, self.editor.gap(now, width - now)].concat();
        }
        let text = [indent.as_slice(), &line[rest..]].concat();
        self.pos.col = p.col.saturating_sub(rest) + at;
        self.insertion.kept = kept;
        self.insertion.own_indent = true;
        if self.insertion.start.row == p.row {
            let start = self.insertion.start.col.saturating_sub(rest);
            self.insertion.start.col = start + indent.len();
        }
        if mark {
            self.insertion.typed.pop();
        }
        self.editor.buffer.edit(p.row - 1, 1, vec![text.into()])
    }

    /// Put the value of an abbreviation in the place of the word before the cursor.
    pub(crate) fn abbreviate(&mut self) -> Result<()> {
        if self.editor.flag("paste") || self.insertion.replace {
            return Ok(());
        }
        let p = self.pos;
        if self.insertion.completed == Some(p) {
            return Ok(());
        }
        let line = self.line(p.row);
        let limit = if self.insertion.start.row == p.row {
            self.insertion.start.col.min(p.col)
        } else {
            0
        };
        let mut start = p.col;
        while start > limit && word(line[start - 1]) {
            start -= 1;
        }
        let name = line[start..p.col].to_vec();
        if let Some(mapping) = self.editor.abbreviation(false, &name) {
            self.erase(Pos::new(p.row, start), p)?;
            self.insertion.forget(&name);
            let text = self.keys_of(&mapping, &mut std::io::sink());
            let lines = text.iter().map(|&b| if b == b'\r' { b'\n' } else { b });
            self.type_text(&lines.collect::<Vec<u8>>())?;
        }
        Ok(())
    }

    /// The end of an insertion: its copies, and the other lines of a block.
    fn end_insertion(&mut self, abbreviations: bool) -> Result<()> {
        if abbreviations {
            self.abbreviate()?;
        }
        self.editor.end_mode();
        let mut text = self.insertion.typed.clone();
        let turns = std::mem::take(&mut self.insertion.turns);
        let copies = std::mem::replace(&mut self.insertion.copies, 1).max(1) - 1;
        if text.len().saturating_mul(copies) > MOST_TEXT {
            return Err(TOO_LONG);
        }
        let indents = self.indents() || self.editor.soft_stops().is_some();
        let wraps = self.editor.num("textwidth") + self.editor.num("wrapmargin") > 0;
        let plain = !indents && !wraps && !self.editor.flag("expandtab") && !self.insertion.replace;
        if copies > 0 && plain && turns.is_empty() && (!text.is_empty() || self.insertion.open) {
            let one = if self.insertion.open {
                [b"\n", text.as_slice()].concat()
            } else {
                text.clone()
            };
            self.insert(&one.repeat(copies))?;
            if !one.contains(&b'\n') {
                let col = self.pos.col - one.len();
                self.entry = Some(Pos::new(self.pos.row, col));
            }
        } else {
            for _ in 0..copies {
                self.entry = None;
                if self.insertion.open {
                    self.open_line(true)?;
                }
                let mut from = 0;
                for (at, key) in &turns {
                    let at = (*at).clamp(from, text.len());
                    self.type_text(&text[from..at])?;
                    let line = self.line(self.pos.row);
                    self.pos.col = match key {
                        Key::Left => prev(line, self.pos.col),
                        _ => next(line, self.pos.col),
                    };
                    from = at;
                }
                self.type_text(&text[from..])?;
            }
        }
        self.trim_indent()?;
        if let Some((rows, edge)) = self.insertion.block.take() {
            let start = self.insertion.start;
            if !turns.is_empty() {
                let line = self.line(start.row).get(start.col..).unwrap_or_default();
                text = line[..text.len().min(line.len())].to_vec();
            }
            // Without text the other lines stay as they are.
            if !text.is_empty() && !text.contains(&b'\n') {
                for row in rows.into_iter().skip(1) {
                    let Some(col) = self.edge(row, edge)? else {
                        continue;
                    };
                    let line = self.line(row);
                    let line = [&line[..col], &text, &line[col..]].concat();
                    self.editor.buffer.edit(row - 1, 1, vec![line.into()])?;
                }
                if let Some(left) = self.insertion.left {
                    // Escape moves back over a character.
                    let line = self.line(start.row);
                    let col = self.columns().at_column(line, left);
                    self.pos = Pos::new(start.row, next(line, col));
                }
            }
        }
        let _ = self.editor.buffer.mark(b'^', self.pos.row, self.pos.col);
        let start = self.insertion.start.min(self.pos);
        self.editor
            .buffer
            .span((start.row, start.col), (self.pos.row, self.pos.col));
        if !text.is_empty() || !self.insertion.goes_on {
            self.insertion.last = text;
        }
        self.insertion.replaced.clear();
        self.insertion.closes = None;
        self.inserting = false;
        Ok(())
    }

    /// Take back the indent of a line that got no text.
    fn trim_indent(&mut self) -> Result<()> {
        let p = self.pos;
        if std::mem::take(&mut self.insertion.indented) && self.editor.modifiable().is_ok() {
            // The marks of a comment stay, without the blanks after them.
            let line = self.line(p.row);
            let blanks = line.iter().rev().take_while(|b| blank(b)).count();
            if p.col == line.len() && (blanks < line.len() || self.indents()) {
                self.erase(Pos::new(p.row, line.len() - blanks), p)?;
            }
        }
        Ok(())
    }

    /// Put text in as it is: what a terminal says was pasted, and Ctrl-R Ctrl-R.
    pub(crate) fn paste(&mut self, data: &[u8]) -> Result<()> {
        // A terminal sends a pasted newline as a carriage return.
        let mut text = Vec::with_capacity(data.len());
        for (i, &b) in data.iter().enumerate() {
            match b {
                b'\n' if i > 0 && data[i - 1] == b'\r' => (),
                b'\r' => text.push(b'\n'),
                _ => text.push(b),
            }
        }
        if self.inserting && self.editor.prompt_text().is_some() && text.contains(&b'\n') {
            return self.type_text(&text);
        }
        if self.inserting {
            self.insertion.indented = false;
            if self.insertion.replace {
                // It takes the place of characters, as typed text does, but not of the end of
                // a line.
                for line in text.split_inclusive(|&b| b == b'\n') {
                    let plain = line.strip_suffix(b"\n").unwrap_or(line);
                    self.type_plain(plain)?;
                    if plain.len() < line.len() {
                        self.insert(b"\n")?;
                        self.insertion.typed.push(b'\n');
                        self.insertion.replaced.clear();
                    }
                }
                return Ok(());
            }
            self.insert(&text)?;
            self.insertion.typed.extend_from_slice(&text);
            return Ok(());
        }
        self.editor.modifiable()?;
        if self.is_mid_command() {
            return Err(NO_COMMAND);
        }
        let selected = self
            .anchor
            .map(|(anchor, shape)| (anchor.min(self.pos), shape));
        if let Some((start, shape)) = selected {
            return self.paste_over(start, shape, data, &text);
        }
        self.reset();
        self.keys.push(Key::Paste(data.to_vec()));
        if self.pos.col > 0 {
            let line = self.line(self.pos.row);
            self.pos.col = next(line, self.pos.col);
        }
        self.insert(&text)?;
        self.pos.col = prev(self.line(self.pos.row), self.pos.col);
        Ok(())
    }

    /// Paste in place of the selection, which goes into a register as if it was deleted.
    /// Measured: in place of lines, it goes in at the place of the cursor after the deletion, which
    /// is behind the blanks of the next line. At the end of the text it gets a line of its own,
    /// or the empty line that is there.
    fn paste_over(&mut self, start: Pos, shape: Shape, data: &[u8], text: &[u8]) -> Result<()> {
        let left = match (shape, self.anchor) {
            (Shape::Block, Some((anchor, _))) => {
                self.block_between(anchor, self.pos, self.selected_to_end)
                    .left
            }
            _ => 0,
        };
        self.selection_command((0, b'd'), 0)?;
        self.keys = vec![Key::Paste(data.to_vec())];
        self.size = None;
        if self.editor.buffer.is_empty() {
            self.unsay();
        } else if start.row > self.end() && !self.line(self.end()).is_empty() {
            let end = self.end();
            self.editor
                .buffer
                .edit(end, 0, vec![Text::from(&b""[..])])?;
        }
        let row = start.row.min(self.end());
        let line = self.line(row);
        let col = match shape {
            Shape::Block => self.columns().reach(line, left).0,
            Shape::Lines => self.pos.col,
            _ => start.col,
        };
        self.pos = Pos::new(row, col.min(line.len()));
        self.insert(text)?;
        self.pos.col = prev(self.line(self.pos.row), self.pos.col);
        Ok(())
    }

    /// Insert text at the cursor, which goes to its end.
    pub(crate) fn insert(&mut self, data: &[u8]) -> Result<()> {
        if data.is_empty() {
            return Ok(());
        }
        let Pos { row, col } = self.pos;
        let line = self.line(row);
        let bytes = [&line[..col], data, &line[col..]].concat();
        let lines: Vec<_> = bytes.split(|&b| b == b'\n').map(Text::from).collect();
        let last = data.rsplit(|&b| b == b'\n').next().unwrap_or_default();
        self.pos = if last.len() == data.len() {
            Pos::new(row, col + data.len())
        } else {
            Pos::new(row + lines.len() - 1, last.len())
        };
        self.changed = Some(Pos::new(self.pos.row, self.pos.col.saturating_sub(1)));
        self.enter_change(match self.pos.row == row {
            true => Pos::new(row, col),
            false => Pos::new(self.pos.row, 0),
        });
        let old = usize::from(!self.editor.buffer.is_empty());
        self.editor.buffer.edit(row - 1, old, lines)
    }
}
