//! Horizontal scrolling keeps a long line and its cursor together.
//! Number field and ruler placement follow the vi and view captures.
use crate::edit::Visual;
use crate::motion::{next, Pos, Shape};
use crate::rows::Rows;
use bu_bytes::{ByteSlice, Unit};
use bu_lines::{coded, Columns, ListChars};
use bu_screen::Key;

pub(crate) const PLAIN: Columns = Columns {
    tabstop: 8,
    list: false,
};

/// The most steps of a search that only shows where a pattern matches, for a tenth of a
/// second or so.
const SHOWN: usize = 4_000_000;

/// How a character stands out.
#[derive(Clone, Copy, PartialEq)]
enum Mark {
    None,
    Selected,
    /// It matches the last search.
    Match,
}

impl Mark {
    // ECMA-48 SGR: negative image, or black on yellow.
    fn on(self) -> &'static [u8] {
        match self {
            Mark::None => b"",
            Mark::Selected => b"\x1b[7m",
            Mark::Match => b"\x1b[30;43m",
        }
    }
    fn off(self) -> &'static [u8] {
        match self {
            Mark::None => b"",
            Mark::Selected => b"\x1b[27m",
            Mark::Match => b"\x1b[39;49m",
        }
    }
}

/// What list shows in a line, and where the blanks around its text end and start.
struct Shown<'a> {
    chars: &'a ListChars,
    lead: usize,
    trail: usize,
}

impl Shown<'_> {
    /// What stands for a blank at an offset. A tab has several cells.
    fn blank(&self, at: usize, unit: Unit) -> Option<char> {
        let chars = self.chars;
        match unit {
            Unit::Scalar(' ') if at >= self.trail && chars.trail.is_some() => chars.trail,
            Unit::Scalar(' ') if at < self.lead && chars.lead.is_some() => chars.lead,
            Unit::Scalar(' ') => chars.space,
            Unit::Scalar('\u{a0}' | '\u{202f}') => chars.nbsp,
            _ => None,
        }
    }
}

/// Puts cells in the rows of the screen, one after the other.
struct Painter<'a> {
    rows: &'a Rows,
    out: Vec<Painted>,
    /// How many rows there are for the line.
    most: usize,
    /// The column that comes next, and the one after the end of the row.
    col: usize,
    edge: usize,
    shown: Mark,
    /// The columns where text that is above the screen shows as <.
    hidden: usize,
}

/// A row of the screen, and how many of its cells have something.
#[derive(Default)]
pub(crate) struct Painted {
    pub text: Vec<u8>,
    pub cells: usize,
}

impl Painter<'_> {
    /// Go to the next cell. Returns whether there is one.
    fn next(&mut self) -> bool {
        if self.col < self.edge {
            return true;
        }
        self.turn(Mark::None);
        if !self.rows.wrap || self.out.len() == self.most {
            return false;
        }
        self.begin();
        true
    }

    /// Start a row, with what showbreak puts there.
    fn begin(&mut self) {
        let mut row = Painted::default();
        if self.edge > 0 && self.rows.marked > 0 {
            row.text.extend_from_slice(&self.rows.mark);
            row.cells = self.rows.marked;
        }
        self.col = self.edge + row.cells;
        self.edge += self.rows.width;
        self.out.push(row);
    }

    fn turn(&mut self, mark: Mark) {
        if self.shown != mark {
            if let Some(row) = self.out.last_mut() {
                row.text.extend_from_slice(self.shown.off());
                row.text.extend_from_slice(mark.on());
            }
            self.shown = mark;
        }
    }

    /// Put a character in some cells of one row.
    fn put(&mut self, text: &[u8], cells: usize, mark: Mark) -> bool {
        if !self.next() {
            return false;
        }
        self.turn(mark);
        let hidden = self.col < self.hidden;
        if let Some(row) = self.out.last_mut() {
            match hidden {
                true => row.text.extend(std::iter::repeat_n(b'<', cells)),
                false => row.text.extend_from_slice(text),
            }
            row.cells += cells;
        }
        self.col += cells;
        true
    }
}

/// Put a line's text on the screen from a column on, in at most some rows.
fn render(
    rows: &Rows,
    list: Option<&ListChars>,
    line: &[u8],
    from: usize,
    most: usize,
    mark: impl Fn(usize, usize, usize) -> Mark,
) -> Vec<Painted> {
    let mut paint = Painter {
        rows,
        out: Vec::new(),
        most,
        col: from,
        edge: from,
        shown: Mark::None,
        hidden: if rows.wrap && from > 0 { from + 3 } else { 0 },
    };
    paint.begin();
    let list = list.map(|chars| {
        let blank = |b: &u8| matches!(b, b' ' | b'\t');
        let trail = line.iter().rev().take_while(|b| blank(b)).count();
        Shown {
            chars,
            lead: line.iter().take_while(|b| blank(b)).count(),
            trail: line.len() - trail,
        }
    });
    let mut utf8 = [0; 4];
    // Whether a mark stands for the last character.
    let mut replaced = false;
    for (place, unit) in rows.from(line, from) {
        if place.end <= from && (place.end < from || place.cells > 0) {
            continue;
        }
        let text = &line[place.at..place.at + unit.width()];
        if place.cells == 0 {
            // It combines with the character before it, which is in the last cell.
            if !replaced {
                if let Some(row) = paint.out.last_mut().filter(|row| row.cells > 0) {
                    row.text.extend_from_slice(text);
                }
            }
            continue;
        }
        replaced = false;
        while paint.col < place.start {
            if paint.col == paint.edge {
                // The mark at the start of a row comes first.
                if !paint.next() {
                    return paint.out;
                }
                continue;
            }
            // A wide character that did not fit left a cell.
            let at_edge = paint.col + 1 == paint.edge && place.cells == 2;
            if !paint.put(if at_edge { b">" } else { b" " }, 1, Mark::None) {
                return paint.out;
            }
        }
        let before = paint.col.saturating_sub(place.start);
        let wanted = mark(place.at, place.start, place.cells);
        let stands = list.as_ref().and_then(|list| list.blank(place.at, unit));
        // What is shown in one piece, or a cell at a time where it can go on in the next row.
        let more = place.end > paint.edge || place.at + unit.width() < line.len();
        let sides = list.as_ref().filter(|_| !rows.wrap).map(|list| list.chars);
        let first = sides.and_then(|chars| chars.precedes);
        let last = sides.and_then(|chars| chars.extends);
        let cells: Vec<char> = if let Some(c) = first.filter(|_| from > 0 && paint.col == from) {
            // The line goes on at the left.
            let mut cells = vec![' '; place.cells];
            cells[before] = c;
            replaced = true;
            cells
        } else if let Some(c) = last.filter(|_| more && place.end >= paint.edge) {
            let mut cells = vec![' '; place.cells];
            cells[paint.edge - 1 - place.start] = c;
            replaced = true;
            cells
        } else if let Some(code) = coded(unit) {
            code.chars().collect()
        } else if let Some(c) = stands {
            vec![c]
        } else {
            match unit {
                Unit::Scalar('\t') if !rows.columns.list => {
                    let chars = list.as_ref().and_then(|list| list.chars.tab);
                    let (first, second, last) = chars.unwrap_or((' ', ' ', None));
                    let cell = |cell| match last {
                        Some(last) if cell + 1 == place.cells => last,
                        _ if cell == 0 => first,
                        _ => second,
                    };
                    (0..place.cells).map(cell).collect()
                }
                // ASCII caret notation.
                Unit::Scalar(c) if c.is_ascii_control() => {
                    vec!['^', char::from(c as u8 ^ 0x40)]
                }
                _ if before > 0 || !rows.wrap && place.end > paint.edge => {
                    // Half of a wide character at a side of the screen.
                    let half = if before > 0 { '<' } else { '>' };
                    vec![half; place.cells]
                }
                _ => {
                    if !paint.put(text, place.cells, wanted) {
                        return paint.out;
                    }
                    continue;
                }
            }
        };
        for c in cells.into_iter().skip(before) {
            if !paint.put(c.encode_utf8(&mut utf8).as_bytes(), 1, wanted) {
                return paint.out;
            }
        }
        while paint.col < place.end && paint.col + 1 < paint.edge {
            // The rest of a row before a word that did not fit.
            paint.put(b" ", 1, wanted);
        }
    }
    if let Some(c) = list.and_then(|list| list.chars.eol) {
        paint.put(c.encode_utf8(&mut utf8).as_bytes(), 1, Mark::None);
    }
    paint.turn(Mark::None);
    paint.out
}

/// Text that is on one row, such as a message, from a column on.
pub(crate) fn one_row(text: &[u8], from: usize, width: usize) -> Vec<u8> {
    let rows = Rows::plain(width);
    let mut painted = render(&rows, None, text, from, 1, |_, _, _| Mark::None);
    painted.pop().unwrap_or_default().text
}

impl Visual {
    /// The mode, as showmode shows it, and the register that a macro goes to.
    pub(crate) fn mode(&self) -> String {
        let paste = if self.editor.flag("paste") {
            " (paste)"
        } else {
            ""
        };
        let mut mode = if !self.editor.flag("showmode") {
            String::new()
        } else if self.inserting {
            let kind = if self.insertion.replacing() {
                "REPLACE"
            } else {
                "INSERT"
            };
            format!("-- {kind}{paste} --")
        } else if self.insertion.once.is_some() {
            "-- (insert) --".into()
        } else {
            match self.anchor {
                Some((_, Shape::Lines)) => "-- VISUAL LINE --".into(),
                Some((_, Shape::Block)) => "-- VISUAL BLOCK --".into(),
                Some(_) => "-- VISUAL --".into(),
                None => String::new(),
            }
        };
        if let Some((name, _)) = self.recording {
            mode += &format!("recording @{}", char::from(name));
        }
        mode
    }

    /// The keys of a command that is not complete, or the size of what is selected.
    fn pending(&self) -> String {
        if !self.editor.flag("showcmd") {
            return String::new();
        }
        let Some((anchor, shape)) = self.anchor.filter(|_| self.is_between_keys()) else {
            let mut bytes = Vec::new();
            let quote = self.insertion.waiting().map(Key::Byte);
            let keys = match self.inserting {
                true => quote.as_slice(),
                false => &self.keys[..],
            };
            for key in keys.iter().chain(&self.waiting) {
                crate::typing::encode(key, &mut bytes);
            }
            let text: String = String::from_utf8_lossy(&bytes)
                .chars()
                .flat_map(|c| match c as u32 {
                    0..32 => vec!['^', char::from(c as u8 | 0x40)],
                    _ => vec![c],
                })
                .collect();
            // The last of them show.
            let skip = text.chars().count().saturating_sub(10);
            return text.chars().skip(skip).collect();
        };
        let (from, to) = (anchor.min(self.pos), anchor.max(self.pos));
        let rows = to.row - from.row + 1;
        match (shape, self.block()) {
            (Shape::Block, Some(block)) => {
                let width = match block.right {
                    usize::MAX => (self.columns().width(self.line(self.pos.row)) + 1)
                        .saturating_sub(block.left),
                    right => right + 1 - block.left,
                };
                format!("{rows}x{width}")
            }
            (Shape::Lines, _) => rows.to_string(),
            _ if rows > 1 => rows.to_string(),
            _ => {
                let line = self.line(from.row);
                let end = next(line, to.col).min(line.len());
                // The end of the line counts when the selection goes up to it.
                let past = usize::from(self.goal == Some(usize::MAX) || to.col >= line.len());
                let count = line[from.col..end].units().count() + past;
                let bytes = end - from.col + past;
                match count == bytes {
                    true => count.max(1).to_string(),
                    false => format!("{count}-{bytes}"),
                }
            }
        }
    }

    /// Where the lines on the screen match the last search, with hlsearch.
    fn found_on_screen(&self, height: usize, here: Pos) -> Vec<Vec<(usize, usize)>> {
        if let Some(((row, from), (_, to), _)) = self.editor.question() {
            let mut found = vec![Vec::new(); height];
            if let Some(found) = row.checked_sub(self.top).and_then(|at| found.get_mut(at)) {
                found.push((from, to));
            }
            return found;
        }
        let typing = self.typed_search();
        let all = self.editor.flag("hlsearch");
        if typing.is_none() && (self.unlit || !all) {
            return Vec::new();
        }
        let Some(re) = self.editor.search_again(typing.unwrap_or_default()) else {
            return Vec::new();
        };
        re.limit(SHOWN);
        let buffer = &self.editor.buffer;
        let mut found = vec![Vec::new(); height];
        // A match that starts in the line above can begin on the screen with \zs.
        for row in self.top.saturating_sub(1).max(1)..self.top + height {
            let mut at = 0;
            while let Ok(Some(hit)) = re.find_from(buffer, row, at) {
                let (from, to) = (hit.from(), hit.to());
                let line = buffer.line(from.row).unwrap_or_default();
                let end = if to.row > from.row {
                    line.len()
                } else {
                    to.col
                };
                let shown = from.row.checked_sub(self.top);
                if let Some(places) = shown.and_then(|at| found.get_mut(at)) {
                    if all || Pos::new(from.row, from.col) == here {
                        places.push((from.col, end));
                    }
                }
                at = end.max(next(line, from.col));
                if from.row > row || at >= line.len() {
                    break;
                }
            }
        }
        found
    }

    /// The pattern of a search that is being typed, with incsearch.
    fn typed_search(&self) -> Option<&[u8]> {
        let line = self.prompt.line();
        (matches!(self.asking, Some(b'/' | b'?'))
            && self.editor.flag("incsearch")
            && !line.is_empty())
        .then_some(line)
    }

    /// Where the search that is being typed goes, which the screen shows.
    fn preview(&self) -> Option<Pos> {
        let re = self.editor.search_again(self.typed_search()?)?;
        re.limit(SHOWN);
        self.search_with(&re, self.pos, self.asking == Some(b'?'), false, 1)
            .ok()
    }

    pub(crate) fn columns(&self) -> Columns {
        let tabstop = self.editor.num("tabstop");
        Columns {
            tabstop: if tabstop == 0 { PLAIN.tabstop } else { tabstop },
            // A tab that has characters of its own is as wide as without list.
            list: self.editor.flag("list") && self.list_chars().tab.is_none(),
        }
    }

    pub(crate) fn list_chars(&self) -> ListChars {
        ListChars::parse(self.editor.value("listchars")).unwrap_or_default()
    }
    /// The rows of the lines that are on the screen, and where the cursor is.
    fn text_rows(&self, here: Pos, selecting: bool) -> (Vec<Painted>, (usize, usize)) {
        let height = self.height;
        let rows = self.rows();
        let relative = self.editor.flag("relativenumber");
        let numbered = self.editor.numbered();
        let found = self.found_on_screen(height, here);
        let typing = self.typed_search().is_some();
        let number = self.number_width();
        let block = self.block();
        let chars = self.list_chars();
        let list = Some(&chars).filter(|_| self.editor.flag("list"));
        let mut out: Vec<Painted> = Vec::with_capacity(height);
        let mut cursor = (1, 1);
        let mut row = self.top;
        while out.len() < height {
            if row > self.end() {
                out.push(Painted {
                    text: b"~".to_vec(),
                    cells: 1,
                });
                continue;
            }
            let text = self.line(row);
            let skip = if row == self.top { self.skip } else { 0 };
            let room = height - out.len();
            let tall = self.tall(row) - skip;
            if tall > room && row > self.top && here.row != row {
                self.cut_line(&mut out, row, height);
                break;
            }
            let selected = |i: usize, col: usize, cells: usize| {
                selecting
                    && self.anchor.is_some_and(|(a, shape)| {
                        let (start, end) = (a.min(self.pos), a.max(self.pos));
                        match shape {
                            Shape::Lines => (start.row..=end.row).contains(&row),
                            Shape::Block => block.is_some_and(|block| {
                                (block.top..=block.bottom).contains(&row)
                                    && col + cells > block.left
                                    && col <= block.right
                            }),
                            _ => (start..=end).contains(&Pos::new(row, i)),
                        }
                    })
            };
            let matched = found.get(row - self.top).map_or(&[][..], Vec::as_slice);
            let from = if rows.wrap {
                skip * rows.width
            } else {
                self.left
            };
            let mut painted = render(&rows, list, text, from, room, |i, col, cells| {
                if selected(i, col, cells) {
                    Mark::Selected
                } else if matched.iter().any(|&(from, to)| (from..to).contains(&i)) {
                    // Where a search that is typed goes stands out from the others.
                    match typing && row == here.row && i >= here.col {
                        true => Mark::Selected,
                        false => Mark::Match,
                    }
                } else {
                    Mark::None
                }
            });
            if text.is_empty() && selected(0, 0, 1) && list.is_none_or(|l| l.eol.is_none()) {
                painted[0].text.extend_from_slice(b"\x1b[7m \x1b[27m");
                painted[0].cells += 1;
            }
            if number > 0 {
                let w = number - 1;
                let num = match row.abs_diff(self.pos.row) {
                    0 if relative && numbered => format!("{row:<w$} "),
                    distance if relative => format!("{distance:>w$} "),
                    _ => format!("{row:>w$} "),
                };
                for (i, line) in painted.iter_mut().enumerate() {
                    let blank = vec![b' '; number];
                    let num = match i + skip {
                        0 => &num.as_bytes()[num.len() - number..],
                        _ => &blank,
                    };
                    line.text.splice(0..0, num.iter().copied());
                    line.cells += number;
                }
            }
            if row == here.row {
                let col = self.cursor_column(&rows, here);
                cursor = match rows.wrap {
                    true => (
                        out.len() + (col / rows.width).saturating_sub(skip) + 1,
                        number + col % rows.width + 1,
                    ),
                    false => (out.len() + 1, number + col.saturating_sub(self.left) + 1),
                };
            }
            out.extend(painted);
            row += 1;
        }
        (out, cursor)
    }

    /// Where the cursor is in its line: at the end of a tab, and at the start of any other
    /// character.
    fn cursor_column(&self, rows: &Rows, here: Pos) -> usize {
        let line = self.line(here.row);
        match self.inserting {
            true => rows.place(line, here.col).start,
            false => rows.column(line, here.col),
        }
    }

    /// Show that a line does not fit in the rest of the screen, as the option display says.
    fn cut_line(&self, out: &mut Vec<Painted>, row: usize, height: usize) {
        let display = self.editor.value("display");
        let has = |name: &[u8]| display.split(|&b| b == b',').any(|part| part == name);
        let mark = |text: &[u8]| Painted {
            text: text.to_vec(),
            cells: text.len(),
        };
        let cut = has(b"truncate");
        if has(b"lastline") || cut {
            let rows = self.rows();
            let room = height - out.len() - usize::from(cut);
            if room > 0 {
                let chars = self.list_chars();
                let list = Some(&chars).filter(|_| self.editor.flag("list"));
                out.extend(render(&rows, list, self.line(row), 0, room, |_, _, _| {
                    Mark::None
                }));
            }
            if cut {
                out.push(mark(b"@@@"));
            } else if let Some(last) = out.last_mut() {
                last.text = [
                    one_row(self.line(row), (room - 1) * rows.width, rows.width - 3),
                    b"@@@".to_vec(),
                ]
                .concat();
                last.cells = rows.width;
            }
            return;
        }
        while out.len() < height {
            out.push(mark(b"@"));
        }
    }

    pub fn frame(&mut self, rows: usize, cols: usize) -> (Vec<Vec<u8>>, usize, usize) {
        let rows = rows.max(1);
        let cols = cols.max(1);
        self.cols = cols;
        self.editor.set_screen(rows);
        self.editor.cols = Some(cols);
        let most = match self.editor.open_mode() {
            true => 1,
            false => self.lowered.unwrap_or(rows),
        };
        self.height = rows.saturating_sub(1).min(most).max(1);
        // While a search is typed, the screen shows where it goes.
        let shown = self.preview();
        if shown.is_some() {
            self.previewed = Some((self.top, self.skip));
        }
        let here = shown.unwrap_or(self.pos);
        self.follow(here);
        let layout = self.rows();
        if !layout.wrap {
            self.scroll_sideways(&layout, here);
        }
        let (painted, mut cursor) = self.text_rows(here, true);
        let mut lines: Vec<Vec<u8>> = painted.into_iter().map(|row| row.text).collect();
        lines.resize(rows, Vec::new());
        if self.asking == Some(b':') && self.pager.is_none() {
            if let Some(covered) = &self.covered {
                let mut screen: Vec<_> = covered.iter().map(|t| one_row(t, 0, cols)).collect();
                screen.resize(rows, Vec::new());
                let cursor = self.last_row(&mut screen[rows - 1], here, (rows, cols));
                let cursor = cursor.unwrap_or((rows, 1));
                return (screen, cursor.0, cursor.1);
            }
        }
        let covered = self.covered.take();
        if let Some(pager) = &self.pager {
            // Measured: what is printed comes under the text as it was before the command,
            // or under earlier output.
            if let Some(covered) = covered {
                self.drawn = covered;
            }
            self.drawn.resize(rows - 1, Vec::new());
            let screen = pager.screen(&self.drawn, rows);
            let mut screen: Vec<_> = screen.iter().map(|text| one_row(text, 0, cols)).collect();
            let prompt = pager.prompt();
            screen.push(one_row(prompt.as_bytes(), 0, cols));
            return (screen, rows, prompt.len().min(cols - 1) + 1);
        }
        self.drawn = lines[..rows - 1].to_vec();
        if let Some(pos) = self.show_match.take() {
            if (self.top..=self.bottom()).contains(&pos.row) {
                cursor = self.text_rows(pos, true).1;
            }
        }
        if let Some(at) = self.last_row(&mut lines[rows - 1], here, (rows, cols)) {
            cursor = at;
        }
        (lines, cursor.0, cursor.1)
    }

    /// Fill the last line of the screen. Returns where the cursor is if it is there.
    fn last_row(
        &self,
        status: &mut Vec<u8>,
        here: Pos,
        (rows, cols): (usize, usize),
    ) -> Option<(usize, usize)> {
        let pending = self.pending();
        if let Some(c) = self.asking {
            let column = PLAIN.width(self.prompt.before_cursor()) + 1;
            let shift = (column + 1).saturating_sub(cols);
            let mut text = vec![c];
            text.extend_from_slice(self.prompt.line());
            *status = one_row(&text, shift, cols);
            return Some((rows, column - shift + 1));
        }
        if let Some((.., replacement)) = self.editor.question() {
            let text = [b"replace with ", replacement, b" (y/n/a/q/l/^E/^Y)?"].concat();
            *status = one_row(&text, 0, cols);
            return Some((rows, PLAIN.width(&text).min(cols - 1) + 1));
        }
        if rows < 2 {
            return None;
        }
        let mode = self.mode();
        let msg = match self.message.is_empty() {
            true => mode.as_bytes().into(),
            false => self.short_message(),
        };
        *status = one_row(&msg, 0, cols);
        // view/suite readonly: reserve 18 columns for position and progress.
        let used = PLAIN.width(status);
        let ruler = self.editor.flag("ruler");
        if !ruler && !pending.is_empty() && used + 11 < cols {
            status.resize(status.len() + cols - 11 - used, b' ');
            status.extend(pending.bytes());
        } else if ruler && used + 18 < cols || ruler && cols < 36 && used < cols.div_ceil(2) {
            let start = cols.saturating_sub(18).max(cols.div_ceil(2));
            // The keys of a command that is not complete have 11 columns before that.
            if !pending.is_empty() && used + 28 < cols {
                status.resize(status.len() + cols - 28 - used, b' ');
                status.extend(format!("{pending:<10}").bytes());
            } else {
                status.resize(status.len() + start - used, b' ');
            }
            // On a narrow screen the parts of the ruler are closer.
            let gap = (cols - start).saturating_sub(4).min(14);
            status.extend(self.ruler(here, gap).bytes());
            if cols < 36 {
                *status = one_row(status, 0, cols - 1);
            }
        }
        None
    }

    /// Where the cursor is in the text, and which part of it the screen shows.
    fn ruler(&self, here: Pos, gap: usize) -> String {
        // The byte of the line, and the column if it is another.
        let row = match self.editor.buffer.len() {
            0 => 0,
            _ => self.pos.row,
        };
        let byte = self.pos.col + 1;
        // Measured: a tab counts as wide as it is without list.
        let mut rows = self.rows();
        rows.columns.list = false;
        let column = self.cursor_column(&rows, here) + 1;
        let location = match byte == column {
            _ if self.line(here.row).is_empty() && !self.inserting => format!("{row},0-1"),
            true => format!("{row},{byte}"),
            false => format!("{row},{byte}-{column}"),
        };
        let (above, below) = (self.top - 1, self.end() - self.bottom());
        let progress = match (above, below) {
            (0, 0) => "All".into(),
            (0, _) => "Top".into(),
            (_, 0) => "Bot".into(),
            _ => format!("{:2}%", 100 * above / (above + below)),
        };
        format!("{location:<gap$.gap$}{progress}")
    }
}
