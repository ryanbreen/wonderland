//! The functions of the script language for the text of any file: its lines, places counted in
//! characters, parts of it, registers, marks, changes, and searches. Vim's reference manual,
//! builtin.txt; what they answer to what is wrong is measured.
use super::{
    buffer::RegisterShape,
    builtin::{number, numbers, of_line, texts_of},
    columns::Columns,
    texts,
    value::Value,
    Editor, Result,
};
use bu_bytes::ByteSlice;
use std::{collections::BTreeMap, io::Write, rc::Rc, time::Instant};
use Value::{Number, Text};

const ARGUMENT: &str = "E475: Invalid argument:";
pub(crate) const NO_BUFFER: &str = "E158: Invalid buffer name:";
const NO_ROW: &str = "E966: Invalid line number:";
const NO_COLUMN: &str = "E964: Invalid column number:";
/// How far searchcount() counts if nobody says so.
const COUNTED: i64 = 99;

/// A dictionary of some items.
pub(crate) fn dictionary<'a>(items: impl IntoIterator<Item = (&'a str, Value)>) -> Value {
    let items = items.into_iter();
    let items = items.map(|(name, value)| (name.as_bytes().to_vec(), value));
    items.collect::<BTreeMap<_, _>>().into()
}

/// What an item of a dictionary is, if there is one.
pub(crate) fn item(dict: &Value, name: &str) -> Option<Value> {
    match dict {
        Value::Dict(dict) => dict.items.borrow().get(name.as_bytes()).cloned(),
        _ => None,
    }
}

/// The offset of a character by its number from 1, up to the end of the line.
fn offset_of(line: &[u8], character: usize) -> usize {
    let starts = texts::starts(line, true);
    starts[character.max(1).min(starts.len()) - 1]
}
/// The number of the character at an offset, from 1.
fn character_at(line: &[u8], offset: usize) -> usize {
    let starts = texts::starts(line, true);
    starts.partition_point(|&start| start <= offset).max(1)
}

/// How many words, characters, and bytes a text has.
#[derive(Clone, Copy, Default)]
struct Sizes([usize; 3]);

/// How many bytes of a line are looked at together for its words.
const PART: usize = 256;

impl Sizes {
    fn add(&mut self, text: &[u8], end: usize) {
        let starts = |pair: &[u8]| pair[0].is_ascii_whitespace() && !pair[1].is_ascii_whitespace();
        // A part of a line has few of them, so that a small number holds how many.
        let count = |part: &[u8]| {
            let words = part.windows(2).map(|pair| u8::from(starts(pair)));
            usize::from(words.fold(0u8, u8::wrapping_add))
        };
        self.0[0] += usize::from(text.first().is_some_and(|b| !b.is_ascii_whitespace()));
        for at in (0..text.len()).step_by(PART) {
            self.0[0] += count(&text[at..text.len().min(at + PART + 1)]);
        }
        self.0[1] += end
            + match text.is_ascii() {
                true => text.len(),
                false => text.units().count(),
            };
        self.0[2] += text.len() + end;
    }
    fn join(&mut self, other: &Self) {
        for (own, other) in self.0.iter_mut().zip(other.0) {
            *own += other;
        }
    }
}

/// A part of the text between two places, as getregion() takes it.
struct Region {
    file: usize,
    from: (usize, usize),
    to: (usize, usize),
    shape: RegisterShape,
    exclusive: bool,
}

/// What a line has of a region: its bytes, how many cells of a character that lies across an
/// edge are inside, and where it starts and ends as getregionpos() says it.
struct Slice {
    text: Vec<u8>,
    ends: [(usize, usize); 2],
}

impl Region {
    /// The part of a line, where `length` is that of the line, and `eol` counts what is past it.
    fn of_line(&self, row: usize, line: &[u8], block: (usize, usize), columns: Columns) -> Slice {
        let whole = |from: usize, to: usize| Slice {
            text: line[from..to].to_vec(),
            ends: [(from + 1, 0), (to, 0)],
        };
        match self.shape {
            RegisterShape::Lines => whole(0, line.len()),
            RegisterShape::Chars => {
                let from = if row == self.from.0 { self.from.1 } else { 0 };
                let mut to = line.len();
                if row == self.to.0 {
                    let last = line.get(self.to.1..).unwrap_or_default().units().next();
                    let width = last.map_or(0, |unit| unit.width());
                    let past = self.to.1 >= line.len() && !self.exclusive;
                    to = match (self.exclusive, past) {
                        (true, _) => self.to.1,
                        (_, true) => line.len(),
                        _ => self.to.1 + width,
                    }
                    .min(line.len());
                }
                let from = from.min(line.len());
                whole(from, to.max(from))
            }
            RegisterShape::Block(_) => {
                let (left, right) = block;
                let mut slice = Slice {
                    text: Vec::new(),
                    ends: [(0, 0); 2],
                };
                let mut width = 0;
                for (at, start, cells) in columns.cells_of(line) {
                    let end = start + cells;
                    width = end;
                    if end <= left || start > right {
                        continue;
                    }
                    let unit = line[at..].units().next().map_or(1, |unit| unit.width());
                    if slice.ends[0].0 == 0 {
                        slice.ends[0] = (at + 1, left.saturating_sub(start));
                    }
                    let inside = end.min(right + 1) - start.max(left);
                    let whole = inside == cells;
                    slice.ends[1] = (at + unit, 0);
                    if whole {
                        slice.text.extend_from_slice(&line[at..at + unit]);
                    } else {
                        slice.text.resize(slice.text.len() + inside, b' ');
                        if end > right + 1 {
                            slice.ends[1] = (at + 1, right + 1 - start);
                        }
                    }
                }
                if width <= left {
                    let past = line.len() + 1;
                    slice.ends = [(past, left - width), (past, right + 1 - width)];
                }
                slice
            }
        }
    }
}

impl Editor {
    /// How many cells a part of a line takes.
    pub fn width_between(&self, line: &[u8], from: usize, to: usize) -> usize {
        let columns = self.columns();
        let from = from.min(to);
        columns.width(&line[..to]) - columns.width(&line[..from])
    }
    /// What a row of the screen has in a column: a character, or nothing behind a wide one.
    pub(crate) fn character_at_column(&self, line: &[u8], col: usize) -> Vec<u8> {
        let columns = self.columns();
        let mut found: Option<Vec<u8>> = None;
        for ((at, start, cells), unit) in columns.cells_of(line).zip(line.units()) {
            let bytes = &line[at..at + unit.width()];
            // A tab stands in its last cell.
            let (start, cells) = match bytes {
                b"\t" => (start + cells - 1, 1),
                _ => (start, cells),
            };
            match cells {
                // It is a part of the one before it.
                0 => {
                    if let Some(found) = &mut found {
                        found.extend_from_slice(bytes);
                    }
                }
                cells => match found {
                    Some(found) => return found,
                    None if start == col => found = Some(bytes.to_vec()),
                    None if start < col && col < start + cells => return Vec::new(),
                    None => {}
                },
            }
        }
        found.unwrap_or_else(|| b" ".to_vec())
    }
    pub(crate) fn columns(&self) -> Columns {
        Columns {
            tabstop: self.stops(),
            list: false,
        }
    }
    /// The number of the file that an argument names, whose text has to be there.
    fn there(&mut self, value: &Value) -> Result<Option<usize>> {
        let file = self.buffer_named(value)?;
        let loaded = self.loaded();
        Ok(file.filter(|file| loaded.contains(file)))
    }
    /// Do something where a file is the one that is edited, if its text is there.
    pub(crate) fn there_do<T>(
        &mut self,
        file: usize,
        run: impl FnOnce(&mut Self) -> T,
    ) -> Option<T> {
        match file == self.number {
            true => Some(run(self)),
            false => self.within(file, run),
        }
    }
    /// The file and the place of a list as getpos() has it.
    fn place_of(&mut self, value: &Value) -> Result<(usize, usize, usize)> {
        let Value::List(list) = value else {
            return Err(texts::LIST);
        };
        let all = list.items.borrow();
        let part = |at: usize| all.get(at).map_or(Ok(0), Value::number);
        let (file, row, col) = (part(0)?, part(1)?, part(2)?);
        drop(all);
        let file = if file == 0 { self.number as i64 } else { file };
        let file = usize::try_from(file).unwrap_or(0);
        if !self.loaded().contains(&file) {
            return Err(self.blame(b"", "E681: Buffer is not loaded"));
        }
        let length = |editor: &mut Self| {
            let row = usize::try_from(row).ok().filter(|row| *row > 0);
            let row = row.filter(|row| *row <= editor.buffer.len().max(1));
            row.map(|row| (row, editor.buffer.line(row).unwrap_or_default().len()))
        };
        let Some((row, length)) = self.there_do(file, length).flatten() else {
            return Err(self.blame(row.to_string().as_bytes(), NO_ROW));
        };
        let col = match col {
            i64::MAX | 2_147_483_647 => length + 1,
            col => usize::try_from(col).unwrap_or(0),
        };
        if !(1..=length + 1).contains(&col) {
            return Err(self.blame(col.to_string().as_bytes(), NO_COLUMN));
        }
        Ok((file, row, col - 1))
    }
    /// The parts of the lines of a region, each with its row.
    fn region(&mut self, given: &[Value]) -> Result<Vec<(usize, usize, usize, Slice)>> {
        let (a, b) = (self.place_of(&given[0])?, self.place_of(&given[1])?);
        let kind = match given.get(2).and_then(|how| item(how, "type")) {
            Some(kind) => kind.text()?,
            None => b"v".to_vec(),
        };
        let shape = match &kind[..] {
            b"v" => RegisterShape::Chars,
            b"V" => RegisterShape::Lines,
            [22, width @ ..] if width.iter().all(u8::is_ascii_digit) => {
                RegisterShape::Block(super::value::number_of(width) as usize)
            }
            _ => return Err(self.blame(&kind, "E475: Invalid value for argument type:")),
        };
        let exclusive = match given.get(2).and_then(|how| item(how, "exclusive")) {
            Some(on) => on.is_true()?,
            None => self.value("selection") == b"exclusive",
        };
        if a.0 != b.0 {
            return Ok(Vec::new());
        }
        let ends = [(a.1, a.2), (b.1, b.2)];
        let region = Region {
            file: a.0,
            from: ends[0].min(ends[1]),
            to: ends[0].max(ends[1]),
            shape,
            exclusive,
        };
        let slices = |editor: &mut Self| -> Result<Vec<(usize, usize, usize, Slice)>> {
            let columns = editor.columns();
            let cells = |(row, col): (usize, usize)| {
                let line = editor.buffer.line(row).unwrap_or_default();
                let start = columns.width(&line[..col.min(line.len())]);
                let unit = line.get(col..).unwrap_or_default().units().next();
                (start, unit.map_or(1, |unit| columns.cells(unit, start)))
            };
            let (first, last) = (cells(region.from), cells(region.to));
            let left = first.0.min(last.0);
            let end = match region.exclusive {
                true => first.0.max(last.0).max(1) - 1,
                false => (first.0 + first.1).max(last.0 + last.1) - 1,
            };
            let right = match region.shape {
                RegisterShape::Block(width @ 1..) => left + width - 1,
                _ => end,
            };
            let mut all = Vec::new();
            let mut size = 0;
            for row in region.from.0..=region.to.0 {
                editor.checkpoint()?;
                let line = editor.buffer.line(row).unwrap_or_default();
                let slice = region.of_line(row, line, (left, right.max(left)), columns);
                size += slice.text.len();
                super::value::fits(size)?;
                all.push((region.file, row, line.len(), slice));
            }
            Ok(all)
        };
        self.there_do(region.file, slices).unwrap_or(Ok(Vec::new()))
    }

    /// The name of the register that the one without a name stands for.
    fn unnamed(&self) -> Option<u8> {
        let all = &self.buffer.registers;
        let own = all.get(&b'"')?;
        let mut same = all
            .iter()
            .filter(|(key, other)| **key != b'"' && Rc::ptr_eq(&own.0, &other.0));
        same.next().map(|(key, _)| *key)
    }
    /// setreg() with what getreginfo() says.
    pub(crate) fn set_register_of(&mut self, given: &[Value]) -> Result<Option<Value>> {
        let whole = &given[1];
        if !matches!(whole, Value::Dict(_)) {
            return Ok(None);
        }
        let name = given[0].text()?.first().copied().unwrap_or(b'"');
        let points = item(whole, "points_to");
        let Some(lines) = item(whole, "regcontents") else {
            if let Some(name) = points.map(|name| name.text()).transpose()? {
                let to = name.first().copied().unwrap_or(b'"');
                self.point_to(to);
                return Ok(Some(Number(0)));
            }
            self.buffer.registers.remove(&name);
            return Ok(Some(Number(1)));
        };
        let kind = item(whole, "regtype").map_or(Ok(Vec::new()), |kind| kind.text())?;
        let kind = given.get(2).map_or(Ok(kind), Value::text)?;
        let target = match points {
            Some(to) if name == b'"' => to.text()?,
            _ => vec![name],
        };
        let mut given = vec![Text(target.clone()), lines, Text(kind)];
        if let Text(_) = given[2] {
            let empty = given[2].text()?.is_empty();
            given.truncate(if empty { 2 } else { 3 });
        }
        let done = self.on_text(b"setreg", &given, &mut std::io::sink())?;
        let unnamed = match item(whole, "isunnamed") {
            Some(on) => on.is_true()?,
            None => false,
        };
        if unnamed || target != [name] {
            self.point_to(target.first().copied().unwrap_or(b'"'));
        }
        Ok(done)
    }
    /// Let the register without a name stand for another one.
    pub(crate) fn point_to(&mut self, name: u8) {
        let name = name.to_ascii_lowercase();
        if let Some(register) = self.buffer.registers.get(&name).cloned() {
            self.buffer.registers.insert(b'"', register);
        }
    }

    /// searchcount().
    fn count_found(&mut self, given: Option<&Value>) -> Result<Value> {
        let how = given.cloned().unwrap_or_else(|| dictionary([]));
        if !matches!(how, Value::Dict(_)) {
            return Err("E1206: Dictionary required for argument 1");
        }
        let numbered = |name: &str, usual: i64| item(&how, name).map_or(Ok(usual), |n| n.number());
        let again = numbered("recompute", 1)? != 0;
        let most = numbered("maxcount", COUNTED)?;
        let time = numbered("timeout", 0)?;
        let pattern = match item(&how, "pattern") {
            Some(pattern) => pattern.text()?,
            None => self.last_pattern.clone(),
        };
        if pattern.is_empty() {
            return Ok(dictionary([]));
        }
        if !again {
            if let Some(counted) = &self.counted {
                return Ok(counted.copy());
            }
        }
        let place = match item(&how, "pos") {
            None => (self.buffer.dot.max(1), self.cursor),
            Some(Value::List(list)) => {
                let list = list.items.borrow();
                if list.len() != 3 {
                    let why = b"List format should be [lnum, col, off]";
                    return Err(self.blame(why, ARGUMENT));
                }
                let part = |at: usize| list[at].number().map(|n| n.max(0) as usize);
                (part(0)?, part(1)?.max(1) - 1)
            }
            Some(_) => return Err(self.blame(b"pos", ARGUMENT)),
        };
        let pattern = self.compile_with(&pattern, None, true)?;
        let start = Instant::now();
        let (mut all, mut own, mut exact, mut left) = (0i64, 0i64, false, 0);
        'rows: for row in 1..=self.buffer.len() {
            if row % 64 == 0 {
                self.checkpoint()?;
                if time > 0 && start.elapsed().as_millis() > time as u128 {
                    left = 1;
                    break;
                }
            }
            let mut from = 0;
            while let Some(found) = pattern.find_from(&self.buffer, row, from)? {
                let (first, last) = (found.from(), found.to());
                if first.row != row {
                    break;
                }
                all += 1;
                let at = (first.row, first.col);
                own += i64::from(at <= place);
                exact |= at <= place && place < (last.row, last.col.max(first.col + 1));
                if most > 0 && all > most {
                    left = 2;
                    break 'rows;
                }
                if last.row != row {
                    break;
                }
                let line = self.buffer.line(row).unwrap_or_default();
                let rest = line.get(last.col..).unwrap_or_default();
                match rest.units().next() {
                    Some(_) if last.col > first.col => from = last.col,
                    Some(unit) => from = last.col + unit.width(),
                    None => break,
                }
            }
        }
        let counted = dictionary([
            ("current", Number(own)),
            ("exact_match", Number(exact.into())),
            ("total", Number(all)),
            ("incomplete", Number(left)),
            ("maxcount", Number(most)),
        ]);
        self.counted = Some(counted.copy());
        Ok(counted)
    }

    /// Measured: commands that do what an operator does end the selection, and others leave it.
    pub(crate) fn end_visual(&mut self) {
        if self.selected_from.take().is_some() {
            self.mode = "n";
            self.unselected = true;
        }
    }

    fn count_words(&self) -> Value {
        let end = self.buffer.end();
        let exclusive = self.value("selection") == b"exclusive";
        let (mut whole, mut part) = (Sizes::default(), Sizes::default());
        let here = (self.buffer.dot.max(1), self.cursor);
        let selected = self
            .selected_from
            .filter(|_| matches!(self.mode.as_bytes().first(), Some(b'v' | b'V' | 22)));
        let ends = selected.map(|from| (from.min(here), from.max(here)));
        let block = ends.map(|(from, to)| {
            let columns = self.columns();
            let line = |row| self.buffer.line(row).unwrap_or_default();
            let col = |at: (usize, usize)| columns.column(line(at.0), at.1.min(line(at.0).len()));
            let (left, right) = (col(from).min(col(to)), col(from).max(col(to)));
            let less = usize::from(exclusive && left < right);
            (left, right - less)
        });
        for row in 1..=self.buffer.len() {
            let line = self.buffer.line(row).unwrap_or_default();
            let mut own = Sizes::default();
            own.add(line, end);
            whole.join(&own);
            let Some((from, to)) = ends else {
                if row < here.0 {
                    part.join(&own);
                } else if row == here.0 {
                    let unit = line.get(here.1..).unwrap_or_default().units().next();
                    let stop = here.1.min(line.len()) + unit.map_or(0, |unit| unit.width());
                    part.add(&line[..stop], usize::from(unit.is_none()));
                }
                continue;
            };
            if !(from.0..=to.0).contains(&row) {
                continue;
            }
            let shape = match self.mode.as_bytes().first() {
                Some(b'V') => RegisterShape::Lines,
                Some(22) => RegisterShape::Block(0),
                _ => RegisterShape::Chars,
            };
            let region = Region {
                file: self.number,
                from,
                to,
                shape,
                exclusive: exclusive && from != to,
            };
            let slice = region.of_line(row, line, block.unwrap_or_default(), self.columns());
            let past = match shape {
                RegisterShape::Lines => true,
                RegisterShape::Block(_) => false,
                RegisterShape::Chars => row < to.0 || to.1 >= line.len() && !region.exclusive,
            };
            part.add(&slice.text, if past { end } else { 0 });
        }
        let what = if ends.is_some() { "visual" } else { "cursor" };
        let mut items = BTreeMap::new();
        for (at, name) in ["words", "chars", "bytes"].into_iter().enumerate() {
            items.insert(name.as_bytes().to_vec(), number(whole.0[at]));
            let name = format!("{what}_{name}").into_bytes();
            items.insert(name, number(part.0[at]));
        }
        items.into()
    }

    /// A list of places with the number that says where the user is in it.
    fn trail(places: Vec<Value>, at: usize) -> Value {
        vec![places.into(), number(at)].into()
    }
    /// The changes of a text that g; goes to, as rows and columns.
    fn changed_places(&self) -> Vec<(usize, usize)> {
        let rows = self
            .buffer
            .rows_of(self.buffer.changes.iter().map(|change| change.0));
        let found = |&(id, col): &(u64, usize)| Some((*rows.get(&id)?, col));
        self.buffer.changes.iter().filter_map(found).collect()
    }
    /// How many places back from the end of the list of jumps, or of that of changes, the user
    /// is, which the screen knows.
    fn back_in(&mut self, changes: bool, out: &mut dyn Write) -> Result<usize> {
        self.trail_back = [0; 2];
        if self.ask && self.typist.is_some() && self.aside.is_none() {
            self.window_command(super::maps::WindowCommand::Trails, out)?;
        }
        Ok(self.trail_back[usize::from(changes)])
    }
    fn jump_places(&self) -> Vec<Value> {
        let all = (0..self.count_jumps()).filter_map(|at| self.jump(at));
        let one = |(file, row, col): (usize, usize, usize)| {
            let known = file < super::buffers::KNOWN;
            let name = self.name_of(file).unwrap_or_default().to_vec();
            let mut items = vec![
                ("lnum", number(row)),
                ("bufnr", number(if known { file } else { 0 })),
                ("col", number(col)),
                ("coladd", Number(0)),
            ];
            items.extend((!known).then_some(("filename", Text(name))));
            dictionary(items)
        };
        all.map(one).collect()
    }
    fn marks_of(&mut self, file: usize) -> Vec<Value> {
        let marks = |editor: &mut Self| {
            let all = (b'a'..=b'z').chain(*b"'\"[]^.<>");
            let mark = |key: u8| {
                let (row, col) = editor.buffer.marked(key).ok()?;
                let place = numbers(&[file, row, col + 1, 0]);
                let name = Text(vec![b'\'', key]);
                Some(dictionary([("mark", name), ("pos", place)]))
            };
            all.filter_map(mark).collect()
        };
        self.there_do(file, marks).unwrap_or_default()
    }
    fn far_marks(&self) -> Vec<Value> {
        let mut all = Vec::new();
        for key in (b'A'..=b'Z').chain(b'0'..=b'9') {
            let place = match self.buffer.marked(key) {
                Ok((row, col)) => Some((self.number, row, col)),
                Err(_) => self
                    .far_mark(key)
                    .map(|(file, (row, col))| (file, row, col)),
            };
            let Some((file, row, col)) = place else {
                continue;
            };
            let name = self.name_of(file).unwrap_or_default();
            let known = if file < super::buffers::KNOWN {
                file
            } else {
                0
            };
            all.push(dictionary([
                ("mark", Text(vec![b'\'', key])),
                ("pos", numbers(&[known, row, col + 1, 0])),
                ("file", Text(super::absolute(name))),
            ]));
        }
        all
    }

    /// The functions of this file.
    pub(crate) fn on_editing(
        &mut self,
        name: &[u8],
        given: &[Value],
        out: &mut dyn Write,
    ) -> Result<Option<Value>> {
        let changes_nothing = Ok(Some(Number(1)));
        Ok(Some(match name {
            b"setreg" => return self.set_register_of(given),
            b"appendbufline" | b"setbufline" => {
                let there = self.there(&given[0])?;
                let given = [given[1].clone(), given[2].clone()];
                let Some(file) = there else {
                    return changes_nothing;
                };
                let own: &[u8] = match name {
                    b"setbufline" => b"setline",
                    _ => b"append",
                };
                if matches!(&given[1], Value::List(list) if list.items.borrow().is_empty()) {
                    return Ok(Some(Number(0)));
                }
                let run = |editor: &mut Self| -> Result<Option<Value>> {
                    let row = match &given[0] {
                        Text(text) if text == b"$" => editor.buffer.rows() as i64,
                        row => row.number()?,
                    };
                    if row < i64::from(own == b"setline") || row > editor.buffer.rows() as i64 + 1 {
                        return Ok(Some(Number(1)));
                    }
                    let given = [Number(row), given[1].clone()];
                    editor.on_text(own, &given, &mut std::io::sink())
                };
                let done = self.there_do(file, run);
                return done.unwrap_or(changes_nothing);
            }
            b"getbufoneline" => {
                let list = self.on_text(b"getbufline", given, out)?;
                let first = match &list {
                    Some(Value::List(list)) => list.items.borrow().first().cloned(),
                    _ => None,
                };
                first.unwrap_or(Text(Vec::new()))
            }
            b"bufadd" => {
                let name = given[0].text()?;
                let known = self.number_of(&super::files::expanded(&name));
                match known {
                    Some(number) => Value::from(number),
                    None => Value::from(self.new_file(&super::files::expanded(&name))),
                }
            }
            b"bufload" => {
                let Some(file) = self.buffer_named(&given[0])? else {
                    return Err(self.blame(&given[0].text()?, NO_BUFFER));
                };
                if !self.loaded().contains(&file) {
                    self.unlocked()?;
                    self.load_apart(file, out)?;
                }
                Number(0)
            }
            b"byte2line" => {
                let byte = usize::try_from(given[0].number()? - 1).ok();
                let place = byte.and_then(|byte| self.buffer.line_at_byte(byte));
                place.map_or(Number(-1), |(row, _)| number(row))
            }
            b"charcol" => {
                let line = |row: usize| self.buffer.line(row).unwrap_or_default();
                let past = |row: usize| texts::starts(line(row), true).len();
                let here = self.buffer.dot.max(1);
                if let Value::List(list) = &given[0] {
                    // Measured: the column is one of characters already.
                    let list = list.items.borrow();
                    let row = list.first().map_or(Ok(0), Value::number)?;
                    let row = usize::try_from(row).unwrap_or(0);
                    if !(1..=self.buffer.len().max(1)).contains(&row) {
                        return Ok(Some(Number(0)));
                    }
                    return Ok(Some(match list.get(1) {
                        Some(Text(text)) if text == b"$" => number(past(row)),
                        Some(col) => Number(col.number()?.clamp(0, past(row) as i64)),
                        None => Number(0),
                    }));
                }
                if given[0].text()? == b"$" {
                    return Ok(Some(number(past(here))));
                }
                let place = self.place_named(&given[0])?;
                number(place.map_or(0, |(row, col)| character_at(line(row), col)))
            }
            b"getcharpos" | b"getcursorcharpos" => {
                let own: &[u8] = match name {
                    b"getcharpos" => b"getpos",
                    _ => b"getcurpos",
                };
                if name == b"getcharpos" && given[0].text()? == b"$" {
                    // Measured.
                    let last = self.buffer.len().max(1);
                    return Ok(Some(numbers(&[0, last, 1, 0])));
                }
                let place = self.on_text(own, given, out)?;
                let Some(Value::List(list)) = place else {
                    return Ok(place);
                };
                let mut all = list.items.borrow().clone();
                let (row, col) = (all[1].number()? as usize, all[2].number()? as usize);
                if col > 0 {
                    let line = self.buffer.line(row).unwrap_or_default();
                    all[2] = number(character_at(line, col - 1));
                }
                all.into()
            }
            b"setcharpos" | b"setcursorcharpos" => {
                let mut given = given.to_vec();
                let (own, row, col): (&[u8], _, _) = match name {
                    b"setcharpos" => (b"setpos", 1, 2),
                    _ => (b"cursor", 0, 1),
                };
                let shift = |all: &mut Vec<Value>| -> Result<()> {
                    let at = match all.get(row) {
                        Some(Text(text)) if text == b"$" => self.buffer.rows(),
                        Some(row) => row.number()?.max(0) as usize,
                        None => return Ok(()),
                    };
                    let at = if at == 0 { self.buffer.dot.max(1) } else { at };
                    if let Some(place) = all.get_mut(col) {
                        let n = place.number()?;
                        let line = self.buffer.line(at).unwrap_or_default();
                        if n > 0 {
                            *place = number(offset_of(line, n as usize) + 1);
                        }
                    }
                    Ok(())
                };
                match given
                    .iter()
                    .position(|value| matches!(value, Value::List(_)))
                {
                    Some(at) => {
                        let Value::List(list) = &given[at] else {
                            return Ok(None);
                        };
                        let mut all = list.items.borrow().clone();
                        shift(&mut all)?;
                        given[at] = all.into();
                    }
                    None => shift(&mut given)?,
                }
                return self.on_text(own, &given, out);
            }
            b"virtcol2col" => {
                let shape = self.window_named(&given[0], out)?;
                let (row, col) = (given[1].number()?, given[2].number()?);
                let Some(shape) = shape else {
                    return Ok(Some(Number(-1)));
                };
                let find = |editor: &mut Self| {
                    let row = usize::try_from(row).ok()?;
                    let line = editor.buffer.line(row)?;
                    if line.is_empty() {
                        return Some(0);
                    }
                    let goal = usize::try_from(col).ok()?.max(1) - 1;
                    Some(editor.columns().at_column(line, goal) + 1)
                };
                self.there_do(shape.file, find)
                    .flatten()
                    .map_or(Number(-1), number)
            }
            b"wordcount" => self.count_words(),
            b"searchdecl" => {
                let name = given[0].text()?;
                let global = match given.get(1) {
                    Some(on) => on.is_true()?,
                    None => false,
                };
                if !self.ask || self.typist.is_none() || name.is_empty() {
                    return changes_nothing;
                }
                let local = !global;
                let find = super::maps::WindowCommand::Declaration { name, local };
                let found = self.window_command(find, out)?;
                self.typed |= found;
                Number(i64::from(!found))
            }
            b"changenr" => number(self.buffer.state()),
            b"undofile" => {
                let name = given[0].text()?;
                match name.is_empty() {
                    true => Text(name),
                    false => Text(self.name_of_changes(&name)),
                }
            }
            b"undotree" => {
                let file = match given.first() {
                    Some(value) => match self.there(value)? {
                        Some(file) => file,
                        None => return Err(self.blame(&value.text()?, NO_BUFFER)),
                    },
                    None => self.number,
                };
                let tree = |editor: &mut Self| editor.buffer.tree();
                self.there_do(file, tree).unwrap_or_else(|| dictionary([]))
            }
            b"getregion" => {
                let slices = self.region(given)?;
                texts_of(slices.into_iter().map(|(.., slice)| of_line(&slice.text)))
            }
            b"getregionpos" => {
                let past = match given.get(2).and_then(|how| item(how, "eol")) {
                    Some(on) => on.is_true()?,
                    None => false,
                };
                let lines = self.region(given)?;
                let blocks = matches!(
                    given.get(2).and_then(|how| item(how, "type")),
                    Some(Text(kind)) if kind.starts_with(b"\x16")
                );
                let last = lines.last().map(|line| line.1);
                let one = |(file, row, length, slice): (usize, usize, usize, Slice)| {
                    let mut ends = slice.ends;
                    // Whether it goes on to the next line.
                    let on = Some(row) != last && !blocks;
                    match past {
                        true if on || ends[1].0 < ends[0].0 => ends[1] = (length + 1, 0),
                        false if ends[0].0 > length => ends = [(0, 0); 2],
                        _ => {}
                    }
                    if past && !blocks && length == 0 {
                        ends = [(1, 0); 2];
                    }
                    let end = |(col, off): (usize, usize)| numbers(&[file, row, col, off]);
                    Value::from(vec![end(ends[0]), end(ends[1])])
                };
                let whole = matches!(
                    given.get(2).and_then(|how| item(how, "type")),
                    Some(Text(kind)) if kind == b"V"
                );
                let all = lines.into_iter().map(|line| {
                    let (file, row, length) = (line.0, line.1, line.2);
                    if past && whole {
                        let end = |col| numbers(&[file, row, col, 0]);
                        return Value::from(vec![end(1), end(length + 1)]);
                    }
                    one(line)
                });
                all.collect::<Vec<_>>().into()
            }
            b"getreginfo" => {
                let key = match given.first() {
                    Some(name) => name.text()?.first().copied().unwrap_or(b'"'),
                    None => b'"',
                };
                let key = if key == b'@' { b'"' } else { key };
                let text = match key {
                    b'/' | b':' | b'%' | b'#' | b'.' => Some(self.register_text(key))
                        .filter(|text| !text.is_empty())
                        .map(|text| (vec![of_line(&text)], RegisterShape::Chars)),
                    _ => self.buffer.register(key).map(|(lines, shape)| {
                        let lines = lines.iter().map(|line| of_line(line)).collect();
                        (lines, shape)
                    }),
                };
                let Some((lines, shape)) = text else {
                    return Ok(Some(dictionary([])));
                };
                let kind = match shape {
                    RegisterShape::Lines => b"V".to_vec(),
                    RegisterShape::Chars => b"v".to_vec(),
                    RegisterShape::Block(width) => format!("\x16{width}").into_bytes(),
                };
                let mut items = vec![("regcontents", texts_of(lines)), ("regtype", Text(kind))];
                let unnamed = self.unnamed();
                match key {
                    b'"' => {
                        let to = Text(vec![unnamed.unwrap_or(b'0')]);
                        items.push(("points_to", to));
                    }
                    _ => {
                        let is = Value::from_truth(unnamed == Some(key));
                        items.push(("isunnamed", is));
                    }
                }
                dictionary(items)
            }
            b"getchangelist" => {
                let file = match given.first() {
                    Some(value) => self.there(value)?,
                    None => Some(self.number),
                };
                let Some(file) = file else {
                    return Ok(Some(Vec::new().into()));
                };
                let back = match file == self.number {
                    true => self.back_in(true, out)?,
                    false => 0,
                };
                let places = self.there_do(file, |editor| editor.changed_places());
                let places = places.unwrap_or_default().into_iter();
                let places = places.map(|(row, col)| {
                    dictionary([
                        ("lnum", number(row)),
                        ("col", number(col)),
                        ("coladd", Number(0)),
                    ])
                });
                let places: Vec<_> = places.collect();
                let at = places.len().saturating_sub(back);
                Self::trail(places, at)
            }
            b"getjumplist" => {
                let which = given.first().cloned().unwrap_or(Number(0));
                let shape = match given.get(1) {
                    Some(page) => self.window_on(page.number()?, &which, out)?,
                    None => self.window_named(&which, out)?,
                };
                let Some(shape) = shape else {
                    return Ok(Some(Vec::new().into()));
                };
                if !shape.current {
                    let id = shape.id.saturating_sub(super::builtin::FIRST_WINDOW);
                    let jumps = self.trails.get(&id).map(|trail| trail.0.clone());
                    let own = std::mem::replace(&mut self.jumps, jumps.unwrap_or_default());
                    let places = self.jump_places();
                    self.jumps = own;
                    let at = places.len();
                    return Ok(Some(Self::trail(places, at)));
                }
                let back = self.back_in(false, out)?;
                let places = self.jump_places();
                let at = places.len().saturating_sub(back);
                Self::trail(places, at)
            }
            b"getmarklist" => match given.first() {
                None => self.far_marks().into(),
                Some(value) => match self.buffer_named(value)? {
                    Some(file) => self.marks_of(file).into(),
                    None => Vec::new().into(),
                },
            },
            b"searchcount" => self.count_found(given.first())?,
            b"lispindent" => {
                let row = self.row_named(&given[0])?;
                let there = (1..=self.buffer.len().max(1)).contains(&row);
                match there {
                    true => number(self.lisp_indent(row, 0, &[])),
                    false => Number(-1),
                }
            }
            b"cindent" => {
                let row = self.row_named(&given[0])?;
                if row == 0 || row > self.buffer.len().max(1) {
                    return Ok(Some(Number(-1)));
                }
                if !self.ask || self.typist.is_none() {
                    return Ok(Some(Number(0)));
                }
                self.indentation = 0;
                let ask = super::maps::WindowCommand::Indentation(row);
                self.window_command(ask, out)?;
                number(self.indentation)
            }
            b"swapname" => {
                let file = match self.there(&given[0])? {
                    Some(file) => file,
                    None => return Ok(Some(Text(Vec::new()))),
                };
                let name = self.there_do(file, |editor| editor.copy_name());
                Text(name.flatten().unwrap_or_default().into_bytes())
            }
            b"tagfiles" => {
                let files = self.tag_files_there();
                texts_of(files)
            }
            b"taglist" => {
                let pattern = given[0].text()?;
                if pattern.is_empty() {
                    return Ok(Some(Number(0)));
                }
                let name = [b"/", &pattern[..]].concat();
                let found = self.definitions_of(&name);
                self.detail.clear();
                let Ok((_, all, ..)) = found else {
                    return Ok(Some(Vec::new().into()));
                };
                let all = all.iter().map(super::tags::Definition::described);
                all.collect::<Vec<_>>().into()
            }
            _ => return Ok(None),
        }))
    }
    /// :goto, to a byte of the text by its number from 1.
    pub(crate) fn go_to_byte(&mut self, count: usize) {
        let byte = count.max(1) - 1;
        let last = self.buffer.len().max(1);
        let past = || (last, byte - self.buffer.bytes_before(last));
        let (row, col) = self.buffer.line_at_byte(byte).unwrap_or_else(past);
        self.stand_at(row, col);
        self.went = Some((row, Some(self.cursor)));
    }
}
