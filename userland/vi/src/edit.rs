//! Command mode: counts, registers, operators, and their motions, as Vim's reference manual
//! describes them. One command, including any text typed after it, is an undo group. Dot
//! types the command's keys again at the new cursor, so it is not tied to the old range.
use crate::insert::Insertion;
use crate::motion::{first, next, prev, Keys, Offset, Pos, Shape};
use crate::operate::{Selection, Size};
use bu_bytes::ByteSlice;
use bu_lines::Editor;
use bu_screen::{Key, Prompt};
use std::{io, rc::Rc};

pub type Result<T> = std::result::Result<T, &'static str>;
pub type Text = Rc<[u8]>;

/// ASCII ESC, and the control characters that commands use.
pub const ESCAPE: u8 = 27;
const fn control(key: u8) -> u8 {
    key & 0x1f
}

/// A word of an abbreviation or a tag.
pub fn word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || !b.is_ascii()
}

// Local resource limit for expansion of a counted command. Reject an
// excessive count before starting an edit, including multiplied counts.
pub const MAX_COUNT: usize = 100_000;
const TOO_LARGE: &str = "Count too large";
pub(crate) const NO_CHARACTER: &str = "This key has no character";

/// The keys of the last change, which dot types again.
#[derive(Clone, Default)]
struct Change {
    keys: Vec<Key>,
    /// The size of the selection that the keys changed.
    size: Option<Size>,
}

#[derive(Default)]
pub struct Visual {
    pub editor: Editor,
    pub pos: Pos,
    pub top: usize,
    pub height: usize,
    /// The display column that vertical motions keep, or the maximum for a line's end.
    pub goal: Option<usize>,
    pub backward: bool,
    pub line_mode: bool,
    pub message: Vec<u8>,
    pub prompt: Prompt,
    pub asking: Option<u8>,
    /// The other end of a selection.
    pub anchor: Option<(Pos, Shape)>,
    pub inserting: bool,
    pub insertion: Insertion,
    /// Whether the last key's command failed, which ends a macro and a repeat.
    pub failed: bool,
    pub register: Option<u8>,
    pub redraw: bool,
    pub alert: bool,
    pub cols: usize,
    pub show_match: Option<Pos>,
    /// :noh keeps hlsearch quiet until the next search.
    pub(crate) unlit: bool,
    /// The first line of the screen before a search was typed.
    searched_from: usize,
    /// The register that q records in, and the keys so far.
    pub recording: Option<(u8, Vec<u8>)>,
    pub(crate) filter: Option<(usize, usize)>,
    pub(crate) selected: Option<Selection>,
    pub(crate) expansion: usize,
    /// How a v, a V, or a Ctrl-V after an operator changes what it takes.
    pub(crate) force: Option<Shape>,
    /// Whether the selection goes up to the ends of its lines, as $ leaves it.
    pub(crate) selected_to_end: bool,
    /// The last command was a motion.
    pub(crate) moved: bool,
    /// Where the last change was, for the mark that . names.
    pub(crate) changed: Option<Pos>,
    /// The last keys named a register for the command that follows.
    naming: bool,
    count: usize,
    op: Option<(u8, usize)>,
    prefix: Option<u8>,
    /// The first bytes of a character whose others are to come.
    partial: Vec<u8>,
    pub(crate) keys: Vec<Key>,
    pub(crate) size: Option<Size>,
    /// The columns of a block whose size is that of an earlier one.
    pub(crate) sized: Option<(usize, usize)>,
    /// Whether the motion ends where it says, also at the start of a line.
    pub(crate) exact: bool,
    last: Change,
    repeating: bool,
    find: Option<(u8, Vec<u8>)>,
    /// Where from its match a search goes, for n and N too.
    pub(crate) offset: Offset,
    map_pending: Vec<u8>,
    /// The line of the cursor as it was before it was changed, for U.
    pub(crate) watched: Option<(u64, Text, usize)>,
    /// How many lines the text had then.
    watched_lines: usize,
    /// The last line that was changed before that, as it was.
    original: Option<(u64, Text, usize)>,
    zsize: usize,
}

impl Visual {
    pub fn new(editor: Editor) -> Self {
        let mut v = Self {
            editor,
            top: 1,
            ..Default::default()
        };
        v.sync();
        v
    }
    pub fn sync(&mut self) {
        let row = self.editor.buffer.current().max(1);
        self.pos = Pos::new(row, first(self.line(row)));
        self.goal = None;
    }
    pub(crate) fn reset(&mut self) {
        self.register = None;
        self.filter = None;
        self.zsize = 0;
        self.op = None;
        self.force = None;
        self.exact = false;
        self.prefix = None;
        self.count = 0;
        self.asking = None;
        self.partial.clear();
        self.keys.clear();
        self.size = None;
    }

    /// Take a key as it is typed: record it for a macro, and look for a mapping.
    pub fn key(&mut self, key: Key, out: &mut dyn io::Write) {
        if self.expansion == 0 {
            if let Some((_, keys)) = &mut self.recording {
                encode(&key, keys);
            }
        }
        if self.asking.is_none()
            && self.prefix.is_none()
            && self.partial.is_empty()
            && !self.insertion.quoting()
            && !(self.inserting && self.editor.flag("paste"))
            && (self.expansion == 0 || self.editor.flag("remap"))
        {
            if let Key::Byte(b) = key {
                self.map_pending.push(b);
                let (possible, mapped) = self.editor.mapping(self.inserting, &self.map_pending);
                if possible {
                    if let Some(bytes) = mapped {
                        self.map_pending.clear();
                        self.expand(&bytes, 1, out);
                    }
                    return;
                }
                self.map_pending.pop();
            }
        }
        for b in std::mem::take(&mut self.map_pending) {
            self.raw_key(Key::Byte(b), out);
        }
        self.raw_key(key, out);
    }

    /// Type the keys of a mapping or a register, until one of them fails.
    fn expand(&mut self, mut bytes: &[u8], count: usize, out: &mut dyn io::Write) {
        // Local recursion and work bounds for user-defined mappings.
        if self.expansion >= 32 || bytes.len().saturating_mul(count) > MAX_COUNT {
            self.fail("Recursive or oversized mapping");
            return;
        }
        self.expansion += 1;
        let all = bytes;
        'expand: for _ in 0..count {
            bytes = all;
            while let Some(unit) = bytes.units().next() {
                // The bytes of a character are its own, also where they look like a key.
                let keys: Vec<_> = match unit.width() {
                    1 => decode(&mut bytes).into_iter().collect(),
                    width => {
                        let (character, rest) = bytes.split_at(width);
                        bytes = rest;
                        character.iter().map(|&b| Key::Byte(b)).collect()
                    }
                };
                for key in keys {
                    self.key(key, out);
                    if self.editor.done() || self.failed {
                        break 'expand;
                    }
                }
            }
        }
        self.expansion -= 1;
    }

    fn fail(&mut self, error: &str) {
        self.alert = self.editor.flag("errorbells");
        let mut explained = self.editor.explain(error);
        if error == "Unknown command" && explained == error.as_bytes() {
            let mut keys = Vec::new();
            for key in &self.keys {
                encode(key, &mut keys);
            }
            explained.extend_from_slice(b": ");
            for b in keys {
                match b {
                    0..32 => explained.extend([b'^', b | 0x40]),
                    _ => explained.push(b),
                }
            }
        }
        self.message = if self.editor.flag("terse") {
            b"?".to_vec()
        } else if error == "File is read-only" {
            // view/suite readonly, Vim E45.
            b"E45: 'readonly' option is set (add ! to override)".to_vec()
        } else {
            explained
        };
        self.failed = true;
        self.inserting = false;
        self.reset();
    }

    /// The cursor's line at the last key, if it is not what it was.
    fn changed_line(&self) -> Option<&(u64, Text, usize)> {
        let saved = self.watched.as_ref()?;
        let row = match self.editor.buffer.line_id(self.pos.row) {
            Some(id) if id == saved.0 => self.pos.row,
            _ => self.editor.buffer.position(saved.0)?,
        };
        (self.line(row) != saved.1.as_ref()).then_some(saved)
    }

    fn raw_key(&mut self, key: Key, out: &mut dyn io::Write) {
        let lines = self.editor.buffer.len();
        if std::mem::replace(&mut self.watched_lines, lines) != lines && !self.inserting {
            // Only changes within one line can be taken back.
            (self.watched, self.original) = (None, None);
        }
        let id = self.editor.buffer.line_id(self.pos.row);
        let changed = self.changed_line().is_some();
        let known = self
            .watched
            .as_ref()
            .is_some_and(|saved| Some(saved.0) == id);
        if !known || !changed && !self.inserting {
            // The first typed byte creates line one in an empty buffer.
            let before = if self.inserting && self.watched.is_none() {
                &b""[..]
            } else {
                self.line(self.pos.row)
            };
            let now = id.map(|id| (id, before.into(), self.pos.col));
            let last = std::mem::replace(&mut self.watched, now);
            if changed {
                self.original = last;
            }
        }
        self.message.clear();
        self.failed = false;
        self.moved = false;
        self.naming = false;
        let once = self.insertion.once.is_some();
        if self.keys.is_empty() {
            self.place();
        }
        self.keys.push(key.clone());
        let result = self.assemble(key, out);
        if let Err(e) = result {
            self.fail(e);
        }
        if self.anchor.is_none() && !self.repeating {
            self.sized = None;
        }
        // A selection can reach the end of its line, past the last character.
        let past = self.inserting || self.anchor.is_some();
        self.pos = self.clamp(self.pos, past);
        if self.idle() {
            self.remember_change();
            self.keys.clear();
            self.size = None;
            self.register = None;
            self.place();
            if once {
                self.resume_insertion();
            }
        }
    }

    /// Close the undo group, and keep the keys that made it for dot.
    pub(crate) fn remember_change(&mut self) {
        let changed = self.changed.take();
        let finished = self.editor.buffer.finish();
        if let Some(p) = changed.filter(|_| finished) {
            let p = self.clamp(p, false);
            let _ = self.editor.buffer.mark(b'.', p.row, p.col);
        }
        if finished && !self.keys.is_empty() && !self.repeating {
            self.last = Change {
                keys: std::mem::take(&mut self.keys),
                size: self.size.take(),
            };
        }
    }

    /// Whether a command has ended, so that the next key starts another.
    fn idle(&self) -> bool {
        !self.inserting
            && self.partial.is_empty()
            && self.asking.is_none()
            && self.op.is_none()
            && self.prefix.is_none()
            && self.count == 0
            && self.anchor.is_none()
            && !self.naming
    }

    /// Tell the buffer where the cursor is, so that undoing the next change returns here.
    fn place(&mut self) {
        self.editor.buffer.place(self.pos.row, self.pos.col);
    }

    /// Put the bytes of a character together before a command sees them.
    fn assemble(&mut self, key: Key, out: &mut dyn io::Write) -> Result<()> {
        let Key::Byte(b) = key else {
            for b in std::mem::take(&mut self.partial) {
                self.dispatch(Key::Byte(b), &[b], out)?;
            }
            return self.dispatch(key, &[], out);
        };
        // The first byte of a UTF-8 character tells its length.
        let length = |lead: u8| match lead {
            0xc2..=0xdf => 2,
            0xe0..=0xef => 3,
            0xf0..=0xf4 => 4,
            _ => 1,
        };
        if !self.partial.is_empty() && b & 0xc0 != 0x80 {
            for b in std::mem::take(&mut self.partial) {
                self.dispatch(Key::Byte(b), &[b], out)?;
            }
        }
        self.partial.push(b);
        if self.partial.len() < length(self.partial[0]) {
            return Ok(());
        }
        let character = std::mem::take(&mut self.partial);
        self.dispatch(Key::Byte(character[0]), &character, out)
    }

    fn dispatch(&mut self, key: Key, character: &[u8], out: &mut dyn io::Write) -> Result<()> {
        if self.inserting {
            return self.input_key(key, character);
        }
        if self.asking.is_some() {
            return self.answer(key, character, out);
        }
        if matches!(key, Key::Escape | Key::Byte(3)) {
            self.reset();
            self.unselect();
            return Ok(());
        }
        let k = match key {
            Key::Byte(b) => b,
            Key::Backspace => 8,
            Key::Left => b'h',
            Key::Right => b'l',
            Key::Up => b'k',
            Key::Down => b'j',
            Key::Enter => 13,
            Key::Home => b'0',
            Key::End => b'$',
            Key::Delete => b'x',
            Key::Insert => b'i',
            Key::PageUp => control(b'B'),
            Key::PageDown => control(b'F'),
            Key::Function(_) | Key::Modified(..) if self.prefix.is_none() => return Ok(()),
            Key::Function(_) | Key::Modified(..) => return Err(NO_CHARACTER),
            Key::Paste(data) => return self.paste(&data),
            Key::Escape => unreachable!(),
        };
        // Home is a motion even after a count.
        let digit = k.is_ascii_digit() && matches!(self.keys.last(), Some(Key::Byte(_)));
        if self.prefix.is_none() && digit && (k != b'0' || self.count != 0) {
            self.count = self.count * 10 + usize::from(k - b'0');
            if self.count > MAX_COUNT {
                return Err(TOO_LARGE);
            }
            return Ok(());
        }
        if let Some(prefix) = self.prefix.take() {
            let entered = matches!(self.keys.last(), Some(Key::Enter));
            // An arrow stands for a command, and not for a character or a name.
            if character.is_empty() && !entered && b"rfFtTm'`\"@q".contains(&prefix) {
                return Err(NO_CHARACTER);
            }
            return self.prefixed(prefix, k, character, entered, out);
        }
        let selecting = self.anchor.is_some();
        let object = matches!(k, b'i' | b'a') && (self.op.is_some() || selecting);
        let replacing = k == b'r' && !selecting && self.op.is_none();
        if object
            || replacing
            || matches!(k, b'g' | b'Z' | b'm' | b'"' | b'\'' | b'`' | b'[' | b']')
            || matches!(k, b'f' | b'F' | b't' | b'T' | b'z')
            || k == b'@' && self.op.is_none()
            || k == b'r' && selecting
        {
            self.prefix = Some(k);
            return Ok(());
        }
        if k == b'q' && self.op.is_none() {
            return self.record_macro();
        }
        let rotating = k == b'?' && matches!(self.op, Some((b'?', _)));
        if matches!(k, b'/' | b'?') && !rotating || (k == b':' && self.op.is_none()) {
            if k == b':' {
                let count = std::mem::take(&mut self.count);
                let range = if selecting {
                    self.unselect();
                    "'<,'>".to_owned()
                } else {
                    match count {
                        0 => String::new(),
                        1 => ".".to_owned(),
                        n => format!(".,.+{}", n - 1),
                    }
                };
                self.prompt.edit(Key::Paste(range.into_bytes()));
            }
            self.asking = Some(k);
            self.searched_from = self.top;
            return Ok(());
        }
        self.command((0, k), out)
    }

    /// The key after one that needs another.
    fn prefixed(
        &mut self,
        prefix: u8,
        k: u8,
        character: &[u8],
        entered: bool,
        out: &mut dyn io::Write,
    ) -> Result<()> {
        match (prefix, k) {
            (b'"', r) if r.is_ascii_alphanumeric() || b"\"-_/:.%#".contains(&r) => {
                self.register = Some(r);
                self.naming = true;
                Ok(())
            }
            (b'm', r) if r.is_ascii_alphabetic() || matches!(r, b'\'' | b'`') => {
                self.count = 0;
                let r = if r == b'`' { b'\'' } else { r };
                self.editor.buffer.mark(r, self.pos.row, self.pos.col)
            }
            (b'\'' | b'`', r) => self.go_to_mark(prefix, r),
            (b'f' | b'F' | b't' | b'T', _) => {
                let (op, n) = self.take_count()?;
                let target = if entered { b"\r" } else { character };
                self.find = Some((prefix, target.to_vec()));
                let (p, shape) = self.find_char(prefix, target, n, false)?;
                self.apply(op, p, shape, false)
            }
            (b'i' | b'a', _) => {
                let (op, n) = self.take_count()?;
                self.object(prefix == b'a', k, n, op)
            }
            (b'z', b'0'..=b'9') => {
                self.zsize = self
                    .zsize
                    .saturating_mul(10)
                    .saturating_add(usize::from(k - b'0'));
                self.prefix = Some(prefix);
                Ok(())
            }
            (b'z', _) => {
                let (_, count) = self.take_count()?;
                if self.zsize != 0 {
                    let size = std::mem::take(&mut self.zsize);
                    self.ex(format!("set window={size}").as_bytes(), out)?;
                    self.height = size.min(self.height.max(1));
                }
                self.reposition(k, count)
            }
            (b'@', r) => {
                let (_, count) = self.take_count()?;
                let bytes = self.editor.macro_bytes(r)?;
                self.keys.clear();
                self.expand(&bytes, count.max(1), out);
                if self.failed {
                    // The message of the key that failed stays.
                    self.keys.clear();
                }
                Ok(())
            }
            (b'q', r) if r.is_ascii_alphanumeric() || r == b'"' => {
                self.recording = Some((r, Vec::new()));
                Ok(())
            }
            (b'r', _) => self.replace_characters(character, entered),
            (b'Z', b'Z') => self.ex(b"x", out),
            (b'Z', b'Q') => self.ex(b"q!", out),
            (b'g' | b'[' | b']', _) => self.command((prefix, k), out),
            _ => Err("Unknown command"),
        }
    }

    fn go_to_mark(&mut self, prefix: u8, mark: u8) -> Result<()> {
        let (op, _) = self.take_count()?;
        let mark = if mark == b'`' { b'\'' } else { mark };
        let (row, col) = match self.editor.buffer.marked(mark) {
            // Without a jump before it, the context mark is the start of the text.
            Err("Unset mark") if mark == b'\'' => (1, 0),
            found => found?,
        };
        let lines = prefix == b'\'';
        let col = if lines { first(self.line(row)) } else { col };
        let p = self.clamp(Pos::new(row, col), false);
        let shape = if lines {
            Shape::Lines
        } else {
            Shape::Exclusive
        };
        let start = self.pos;
        self.apply(op, p, shape, !lines)?;
        if op.is_none() {
            self.context(start);
        }
        Ok(())
    }

    /// q starts recording, and ends it.
    fn record_macro(&mut self) -> Result<()> {
        let Some((name, mut keys)) = self.recording.take() else {
            self.prefix = Some(b'q');
            return Ok(());
        };
        // The q that ends the recording is not a part of it.
        keys.pop();
        let lines = keys.split(|&b| b == b'\n').map(Text::from).collect();
        self.editor
            .buffer
            .set_register(name, lines, bu_lines::RegisterShape::Chars);
        Ok(())
    }

    fn answer(&mut self, key: Key, character: &[u8], out: &mut dyn io::Write) -> Result<()> {
        let kind = self.asking.unwrap_or(b':');
        let empty = self.prompt.line().is_empty();
        if matches!(key, Key::Escape | Key::Byte(3)) || key == Key::Backspace && empty {
            self.prompt.clear();
            self.top = self.searched_from;
            self.reset();
            return Ok(());
        }
        let mut line = None;
        if character.len() > 1 {
            self.prompt.edit(Key::Paste(character.to_vec()));
        } else {
            line = self.prompt.edit(key);
        }
        let Some(line) = line else {
            return Ok(());
        };
        self.asking = None;
        if kind == b'!' {
            let (lo, hi) = self.filter.take().ok_or("Missing filter range")?;
            self.editor.filter(lo, hi, &line, out)?;
            self.pos = Pos::new(lo.min(self.end()), 0);
            self.pos.col = first(self.line(self.pos.row));
            self.goal = None;
            return Ok(());
        }
        if kind == b':' {
            return self.ex(&line, out);
        }
        let (op, n) = self.take_count()?;
        let start = self.pos;
        let (p, shape) = self.search_line(kind, &line, n.max(1))?;
        self.apply(op, p, shape, true)?;
        if op.is_none() {
            self.context(start);
        }
        Ok(())
    }

    /// A command whose keys are all here. The first is 0 for a command of one key.
    fn command(&mut self, keys: Keys, out: &mut dyn io::Write) -> Result<()> {
        let k = keys.1;
        self.selected_to_end = self.anchor.is_some() && self.goal == Some(usize::MAX);
        let selects = self.anchor.is_some() && matches!(k, b'v' | b'V' | 22);
        if !selects && !matches!(k, b'j' | b'k' | 10 | 14 | 16) {
            self.goal = None
        }
        if self.op.is_some() && keys.0 == 0 {
            // The shape that an operator takes can be named before its motion.
            self.force = match k {
                b'v' => Some(Shape::Inclusive),
                b'V' => Some(Shape::Lines),
                22 => Some(Shape::Block),
                _ => None,
            }
            .or(self.force);
            if matches!(k, b'v' | b'V' | 22) {
                return Ok(());
            }
        }
        let (op, count) = self.take_count()?;
        let n = count.max(1);
        if keys.0 == 0 && matches!(k, b';' | b',') {
            let (mut kind, target) = self.find.clone().ok_or("No previous find")?;
            if k == b',' {
                kind ^= 0x20;
            } // ASCII case bit swaps the search direction
            let (p, shape) = self.find_char(kind, &target, n, true)?;
            return self.apply(op, p, shape, false);
        }
        // An operator typed twice takes lines: dd, and gUU or gUgU.
        let cased = matches!(k, b'u' | b'U' | b'~' | b'?');
        if op == Some(k) && (keys.0 == 0 || keys.0 == b'g' && cased) {
            if n > 1 && self.pos.row == self.end() {
                return Err("No more lines");
            }
            let row = (self.pos.row + n - 1).min(self.end());
            let col = match k {
                b'y' => self.pos.col,
                _ => first(self.line(row)),
            };
            return self.apply(op, Pos::new(row, col), Shape::Lines, false);
        }
        if op.is_none() {
            if self.anchor.is_some() {
                if self.selection_command(keys, count)? {
                    return Ok(());
                }
            } else if self.normal_command(keys, count, out)? {
                return Ok(());
            }
        }
        let start = self.pos;
        let (p, shape) = self.motion(keys, count, op)?;
        // Vim's help, quote1: these motions always fill the numbered registers.
        let numbered = keys.0 == 0 && b"%(){}nN".contains(&k);
        self.apply(op, p, shape, numbered)?;
        if op.is_none()
            && (matches!(
                keys,
                (0, b'G' | b'n' | b'N' | b'*' | b'#' | b'H' | b'M' | b'L')
            ) || matches!(keys, (0, b'%' | b'(' | b')' | b'{' | b'}'))
                || matches!(keys, (b'[' | b']', _) | (b'g', b'g' | b'*' | b'#' | b'o')))
        {
            self.context(start);
        }
        Ok(())
    }

    /// The commands of command mode that are not motions. Returns whether this was one.
    fn normal_command(
        &mut self,
        keys: Keys,
        count: usize,
        out: &mut dyn io::Write,
    ) -> Result<bool> {
        let n = count.max(1);
        let k = keys.1;
        match keys {
            (0, b'v' | b'V' | 22) => {
                let shape = match k {
                    b'v' => Shape::Inclusive,
                    b'V' => Shape::Lines,
                    _ => Shape::Block,
                };
                self.anchor = Some((self.pos, shape));
            }
            (b'g', b'v') => self.select_again()?,
            (0, b'd' | b'y' | b'c' | b'!' | b'<' | b'>') | (b'g', b'u' | b'U' | b'~' | b'?') => {
                self.op = Some((k, count));
            }
            (0, b'D' | b'C') => {
                let op = Some(k.to_ascii_lowercase());
                if k == b'D' && n == 1 && self.line(self.pos.row).is_empty() {
                    if !self.repeating {
                        self.last = Change {
                            keys: vec![Key::Byte(k)],
                            size: None,
                        };
                    }
                    return Ok(true);
                }
                let (p, shape) = self.motion((0, b'$'), n, op)?;
                self.apply(op, p, shape, false)?;
            }
            (0, b'Y' | b'S') if n > 1 && self.pos.row == self.end() => {
                return Err("No more lines");
            }
            (0, b'Y' | b'S') => {
                let row = (self.pos.row + n - 1).min(self.end());
                let op = if k == b'Y' { b'y' } else { b'c' };
                self.apply(Some(op), Pos::new(row, self.pos.col), Shape::Lines, false)?;
            }
            (0, b'x' | b's' | b'X') => {
                let op = if k == b's' { b'c' } else { b'd' };
                let back = k == b'X';
                if back && self.pos.col == 0 {
                    return Err("No character");
                }
                if op == b'd' && self.line(self.pos.row).is_empty() {
                    self.editor.buffer.touch(self.pos.row);
                    return Ok(true);
                }
                let (p, shape) = self.motion((0, if back { b'h' } else { b'l' }), n, Some(op))?;
                self.apply(Some(op), p, shape, false)?;
            }
            (0, b'i' | b'a' | b'A' | b'I' | b'o' | b'O' | b'R') | (b'g', b'i' | b'I') => {
                self.insert_command(keys, n)?;
            }
            (0 | b'g', b'p' | b'P') => self.put(k == b'p', n, keys.0 == b'g')?,
            (0, b'u' | 18) => {
                for _ in 0..n {
                    self.travel(k == b'u')?;
                }
                self.keys.clear();
            }
            (0, b'.') => self.repeat(count, out)?,
            (0, b'Q') => self.line_mode = true,
            (0, b'&') => self.ex(b"&", out)?,
            (0 | b'g', b'J') => {
                let hi = self.pos.row + n.max(2) - 1;
                self.join(self.pos.row, hi, keys.0 == b'g')?;
            }
            (0, b'U') => {
                // The last line that changed, from wherever the cursor is.
                let saved = self.changed_line().or(self.original.as_ref()).cloned();
                let (id, text, col) = saved.ok_or("No line to restore")?;
                let row = self.editor.buffer.position(id).ok_or("The line is gone")?;
                let now = Text::from(self.line(row));
                self.original = None;
                self.watched = Some((id, now, self.pos.col));
                self.pos = Pos::new(row, col);
                self.editor.buffer.edit(row - 1, 1, vec![text])?;
            }
            (0, b'~') => {
                let line = self.line(self.pos.row);
                if line.is_empty() {
                    return Err("No character");
                }
                let mut end = self.pos;
                for _ in 0..n.min(line.len()) {
                    end.col = next(line, end.col);
                }
                self.change_case(self.pos, end, b'~')?;
                self.editor.buffer.touch(self.pos.row);
                self.pos = end;
            }
            (0, 1 | 24) => self.add(n, k == 24)?,
            (0, 7) => {
                self.message = self.editor.current_name().to_vec();
                self.message.extend_from_slice(
                    format!(" line {} of {}", self.pos.row, self.end()).as_bytes(),
                );
            }
            (0, 12) => self.redraw = true,
            (0, 30) => self.ex(b"e #", out)?,
            (0, 29) => {
                let line = self.line(self.pos.row);
                let mut start = self.pos.col;
                let mut end = start;
                while start > 0 && word(line[start - 1]) {
                    start -= 1;
                }
                while end < line.len() && word(line[end]) {
                    end += 1;
                }
                let tag = line[start..end].to_vec();
                self.editor.tag(&tag, false)?;
                self.sync();
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    pub(crate) fn take_count(&mut self) -> Result<(Option<u8>, usize)> {
        let mut count = std::mem::take(&mut self.count);
        let op = self.op.take();
        if let Some((_, before)) = op {
            if before != 0 {
                count = count.max(1).checked_mul(before).ok_or(TOO_LARGE)?
            }
        }
        if count > MAX_COUNT {
            return Err(TOO_LARGE);
        }
        Ok((op.map(|p| p.0), count))
    }

    /// Remember that the keys so far changed a selection of this size.
    pub(crate) fn changed_selection(&mut self, size: Size, typed: Vec<Key>) {
        // The keys that made the selection are not a part of the change.
        let register = self.register.map(|r| [Key::Byte(b'"'), Key::Byte(r)]);
        self.keys = register.into_iter().flatten().chain(typed).collect();
        self.size = Some(size);
    }

    fn repeat(&mut self, n: usize, out: &mut dyn io::Write) -> Result<()> {
        let Change { mut keys, size } = self.last.clone();
        if keys.is_empty() {
            return Err("No previous change");
        }
        self.keys.clear();
        if let [Key::Byte(b'"'), Key::Byte(r @ b'1'..=b'8'), ..] = &mut keys[..] {
            // "1pu.u. puts each older deletion in turn.
            *r += 1;
            self.last.keys.clone_from(&keys);
        }
        if n > 0 && size.is_none() {
            let digits = |keys: &[Key]| {
                let digit = |k: &&Key| matches!(k, Key::Byte(b'0'..=b'9'));
                keys.iter().take_while(digit).count()
            };
            let at = if keys[0] == Key::Byte(b'"') { 2 } else { 0 };
            keys.drain(at..at + digits(&keys[at..]));
            // POSIX vi Repeat replaces both counts. Keep the 0 motion.
            let op = match &keys[at..] {
                [Key::Byte(b'd' | b'c' | b'<' | b'>' | b'!'), ..] => 1,
                [Key::Byte(b'g'), Key::Byte(b'u' | b'U' | b'~' | b'?'), ..] => 2,
                _ => 0,
            };
            if op > 0 && matches!(keys.get(at + op), Some(Key::Byte(b'1'..=b'9'))) {
                let start = at + op;
                keys.drain(start..start + digits(&keys[start..]));
            }
            keys.splice(at..at, n.to_string().bytes().map(Key::Byte));
            self.last.keys.clone_from(&keys);
        }
        if let Some(size) = size {
            self.select_size(size);
        }
        self.repeating = true;
        for k in keys {
            self.raw_key(k, out);
            if self.failed {
                break;
            }
        }
        self.repeating = false;
        self.sized = None;
        Ok(())
    }

    /// Undo a change, or redo it, and go to where it was.
    fn travel(&mut self, back: bool) -> Result<()> {
        let (row, col) = if back {
            self.editor.buffer.undo()?
        } else {
            self.editor.buffer.redo()?
        };
        let there = row.clamp(1, self.end());
        let col = col.filter(|_| there == row);
        self.pos = Pos::new(there, col.unwrap_or_else(|| first(self.line(there))));
        self.goal = None;
        Ok(())
    }

    pub(crate) fn ex(&mut self, line: &[u8], out: &mut dyn io::Write) -> Result<()> {
        self.editor.buffer.focus(self.pos.row);
        // In screen mode these commands traverse the same history as
        // u and Ctrl-R. Scripted ex retains its compatibility toggle.
        let line = line.trim_ascii_start();
        let line = &line[line.iter().take_while(|&&b| b == b':').count()..];
        self.editor.remember_command(line);
        let range = |b: &u8| !b.is_ascii_alphabetic() && *b != b'&';
        let name = &line[line.iter().take_while(|b| range(b)).count()..];
        let substitute = name.first() == Some(&b'&')
            || name
                .strip_prefix(b"s")
                .is_some_and(|rest| !word(*rest.first().unwrap_or(&b'/')));
        self.editor.buffer.place_there(substitute);
        match line.trim_ascii() {
            b"u" | b"un" | b"undo" => return self.travel(true),
            b"red" | b"redo" => return self.travel(false),
            b"noh" | b"nohl" | b"nohlsearch" => {
                self.unlit = true;
                return Ok(());
            }
            _ => (),
        }
        let old = (self.editor.buffer.current(), self.editor.buffer.revision());
        let name = self.editor.current_name().to_vec();
        let result = self.editor.command(line, &mut io::empty(), out);
        let note = self.editor.take_note();
        if result.is_ok() && !note.is_empty() {
            self.message = note.into_bytes();
        }
        // A command with an address goes to its line, and so does a substitution that only
        // counts. One that changes something does so in any case.
        let flags = line.rsplit(|b| !word(*b)).next().unwrap_or_default();
        let moves = if substitute {
            flags.contains(&b'n')
        } else {
            !line.is_empty() && !line[0].is_ascii_alphabetic()
        };
        if name != self.editor.current_name() || line.starts_with(b"e") {
            self.original = None;
            self.watched = None;
            self.top = 1;
            self.sync();
        } else if result.is_ok() && moves
            || old != (self.editor.buffer.current(), self.editor.buffer.revision())
        {
            self.sync()
        }
        self.editor.take_visual();
        result
    }

    /// Remember where a jump came from, for '' and ``.
    pub(crate) fn context(&mut self, from: Pos) {
        if from != self.pos {
            let _ = self.editor.buffer.mark(b'\'', from.row, from.col);
        }
    }

    /// Ctrl-A and Ctrl-X add to the number at or after the cursor.
    fn add(&mut self, n: usize, subtract: bool) -> Result<()> {
        let row = self.pos.row;
        let line = self.line(row);
        let number = Number::find(line, self.pos.col).ok_or("No number")?;
        let text = number.add(line, n, subtract);
        let end = number.start + text.len();
        let bytes = [&line[..number.start], text.as_slice(), &line[number.end..]].concat();
        self.editor.buffer.edit(row - 1, 1, vec![bytes.into()])?;
        self.pos.col = prev(self.line(row), end);
        Ok(())
    }
}

/// A number in a line: decimal, or hexadecimal or binary after 0x or 0b, as Vim's option
/// nrformats has it by default.
struct Number {
    start: usize,
    end: usize,
    radix: u32,
}

impl Number {
    fn find(line: &[u8], col: usize) -> Option<Self> {
        let digits = |from: usize, radix: u32| {
            from + line[from..]
                .iter()
                .take_while(|&&b| char::from(b).is_digit(radix))
                .count()
        };
        let mut at = 0;
        while at < line.len() {
            let radix = match &line[at..] {
                [b'0', b'x' | b'X', d, ..] if d.is_ascii_hexdigit() => 16,
                [b'0', b'b' | b'B', b'0' | b'1', ..] => 2,
                [d, ..] if d.is_ascii_digit() => 10,
                _ => {
                    at += 1;
                    continue;
                }
            };
            let end = digits(at + if radix == 10 { 0 } else { 2 }, radix);
            if end > col {
                let minus = radix == 10 && at > 0 && line[at - 1] == b'-';
                return Some(Self {
                    start: at - usize::from(minus),
                    end,
                    radix,
                });
            }
            at = end;
        }
        None
    }

    fn add(&self, line: &[u8], n: usize, subtract: bool) -> Vec<u8> {
        let text = String::from_utf8_lossy(&line[self.start..self.end]).into_owned();
        let n = n as u64;
        if self.radix != 10 {
            let (mark, digits) = text.split_at(2);
            let value = u64::from_str_radix(digits, self.radix).unwrap_or(u64::MAX);
            let value = if subtract {
                value.wrapping_sub(n)
            } else {
                value.wrapping_add(n)
            };
            let width = digits.len();
            let upper = digits.bytes().rev().find(u8::is_ascii_alphabetic);
            let digits = match (self.radix, upper.is_some_and(|b| b.is_ascii_uppercase())) {
                (2, _) => format!("{value:0width$b}"),
                (_, true) => format!("{value:0width$X}"),
                _ => format!("{value:0width$x}"),
            };
            return [mark.as_bytes(), digits.as_bytes()].concat();
        }
        let value: i128 = text.parse().unwrap_or(i128::from(i64::MAX));
        let n = i128::from(n);
        let value = if subtract { value - n } else { value + n };
        // Leading zeros stay.
        let digits = text.trim_start_matches('-');
        let width = if digits.len() > 1 && digits.starts_with('0') {
            digits.len()
        } else {
            0
        };
        let sign = if value < 0 { "-" } else { "" };
        format!("{sign}{:0width$}", value.unsigned_abs()).into_bytes()
    }
}

/// A special key in a recorded macro: the byte 0x80 and the key's terminfo capability, the
/// form in which Vim's registers show one.
const SPECIAL: &[(Key, &[u8; 2])] = &[
    (Key::Up, b"ku"),
    (Key::Down, b"kd"),
    (Key::Left, b"kl"),
    (Key::Right, b"kr"),
    (Key::Home, b"kh"),
    (Key::End, b"@7"),
    (Key::Delete, b"kD"),
    (Key::Insert, b"kI"),
    (Key::PageUp, b"kP"),
    (Key::PageDown, b"kN"),
    (Key::Backspace, b"kb"),
];
const PASTE: &[u8] = b"\x80PS";
const PASTED: &[u8] = b"\x80PE";

fn encode(key: &Key, bytes: &mut Vec<u8>) {
    match key {
        Key::Byte(b) => bytes.push(*b),
        Key::Escape => bytes.push(ESCAPE),
        Key::Enter => bytes.push(b'\r'),
        Key::Paste(data) => {
            // Text with the end mark in it is two pastes, so that none of it is keys.
            let mut rest = &data[..];
            while let Some(at) = rest.windows(PASTED.len()).position(|w| w == PASTED) {
                let (piece, after) = rest.split_at(at + 1);
                bytes.extend([PASTE, piece, PASTED].concat());
                rest = after;
            }
            bytes.extend([PASTE, rest, PASTED].concat());
        }
        _ => {
            if let Some((_, name)) = SPECIAL.iter().find(|(special, _)| special == key) {
                bytes.push(0x80);
                bytes.extend(*name);
            }
        }
    }
}

fn decode(bytes: &mut &[u8]) -> Option<Key> {
    if let Some(rest) = bytes.strip_prefix(PASTE) {
        if let Some(end) = rest.windows(PASTED.len()).position(|w| w == PASTED) {
            *bytes = &rest[end + PASTED.len()..];
            return Some(Key::Paste(rest[..end].to_vec()));
        }
    }
    if let [0x80, a, b, rest @ ..] = bytes {
        if let Some((key, _)) = SPECIAL.iter().find(|(_, name)| **name == [*a, *b]) {
            *bytes = rest;
            return Some(key.clone());
        }
    }
    let (&b, rest) = bytes.split_first()?;
    *bytes = rest;
    Some(match b {
        ESCAPE => Key::Escape,
        10 | 13 => Key::Enter,
        8 | 127 => Key::Backspace,
        _ => Key::Byte(b),
    })
}
