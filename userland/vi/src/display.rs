//! Horizontal scrolling keeps a long line and its cursor together.
//! Number field and ruler placement follow the vi and view captures.
use crate::edit::{Visual, ESCAPE, TEXT};
use crate::motion::{next, Pos, Shape};
use crate::rows::Rows;
use bu_bytes::{ByteSlice, Unit};
use bu_lines::{coded, settings::FillChars, Columns, ListChars};
use bu_screen::Key;
use std::borrow::Cow;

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
    /// What the rows after the first one start with, and its cells.
    lead: (Vec<u8>, usize),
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
#[derive(Clone, Default)]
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
        if self.edge > 0 {
            row.text.extend_from_slice(&self.lead.0);
            row.cells = self.lead.1;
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
    hidden: usize,
    mark: impl Fn(usize, usize, usize) -> Mark,
) -> Vec<Painted> {
    let mut paint = Painter {
        rows,
        lead: match rows.wrap {
            true => (rows.lead(line), rows.marked(line)),
            false => Default::default(),
        },
        out: Vec::new(),
        most,
        col: from,
        edge: from,
        shown: Mark::None,
        hidden: from + hidden,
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
            let filler = if at_edge { rows.filler() } else { b" " };
            if !paint.put(filler, 1, Mark::None) {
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
    let mut painted = render(&rows, None, text, from, 1, 0, |_, _, _| Mark::None);
    painted.pop().unwrap_or_default().text
}

/// Text of a message or a command line, whose tabs show as control characters do.
pub(crate) fn with_carets(text: &[u8]) -> Cow<'_, [u8]> {
    match text.contains(&b'\t') {
        true => text
            .split(|&b| b == b'\t')
            .collect::<Vec<_>>()
            .join(&b"^I"[..])
            .into(),
        false => text.into(),
    }
}

/// Show what a key waits for in place of the character in a column.
fn put_sign(line: &mut Vec<u8>, col: usize, sign: &[u8]) {
    if line.contains(&ESCAPE) {
        return;
    }
    let short = (col + 1).saturating_sub(PLAIN.width(line));
    line.resize(line.len() + short, b' ');
    let (at, _) = PLAIN.reach(line, col);
    let end = next(line, at);
    line.splice(at..end, sign.iter().copied());
}

impl Visual {
    /// The mode, as showmode shows it, and the register that a macro goes to.
    pub(crate) fn mode(&self) -> String {
        let paste = if self.editor.flag("paste") {
            " (paste)"
        } else {
            ""
        };
        let completing = self.completing().filter(|_| self.inserting);
        let mut mode = if let Some(text) = completing {
            text
        } else if !self.editor.flag("showmode") {
            String::new()
        } else {
            let once = self.insertion.once.is_some();
            let kind = match (self.insertion.replacing(), self.insertion.over_cells()) {
                (false, _) => "INSERT",
                (true, false) => "REPLACE",
                (true, true) => "VREPLACE",
            };
            let kind = match () {
                () if self.inserting => format!("{kind}{paste}"),
                () if once => format!("({})", kind.to_ascii_lowercase()),
                () => String::new(),
            };
            let selected = match self.anchor {
                _ if self.inserting => "",
                Some((_, Shape::Lines)) => "VISUAL LINE",
                Some((_, Shape::Block)) => "VISUAL BLOCK",
                Some(_) => "VISUAL",
                None => "",
            };
            let mut words = vec![&kind[..], selected];
            words.retain(|word| !word.is_empty());
            match words.join(" ") {
                words if words.is_empty() => words,
                words => format!("-- {words} --"),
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
            let quote = self.insertion.waiting();
            let keys = match self.inserting {
                true => &quote[..],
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
        let from = self.search_start.unwrap_or(self.pos);
        self.search_with(&re, from, self.asking == Some(b'?'), false, 1)
            .ok()
    }

    /// Ctrl-G and Ctrl-T go to the match after and before the one that shows while a search
    /// is typed, and Ctrl-L takes one more character from it. Returns whether the key was one
    /// of those. Vim's reference manual, incsearch.
    pub(crate) fn incremental_key(&mut self, key: &Key) -> bool {
        let Key::Byte(b @ (7 | 12 | 20)) = *key else {
            return false;
        };
        if !matches!(self.asking, Some(b'/' | b'?')) || !self.editor.flag("incsearch") {
            return false;
        }
        let Some(re) = self
            .typed_search()
            .and_then(|line| self.editor.search_again(line))
        else {
            return true;
        };
        let Some(shown) = self.preview() else {
            return true;
        };
        if b == 12 {
            let hit = re.find_from(&self.editor.buffer, shown.row, shown.col);
            if let Some(end) = hit.ok().flatten().map(|hit| hit.to()) {
                let line = self.line(end.row);
                let more = line.get(end.col..).unwrap_or_default();
                let mut more = more[..next(more, 0).min(more.len())].to_vec();
                if matches!(more[..], [b'.' | b'*' | b'[' | b'~' | b'^' | b'$' | b'\\'])
                    || self.asking.is_some_and(|sign| more == [sign])
                {
                    more.insert(0, b'\\');
                }
                if self.editor.flag("smartcase") && self.editor.flag("ignorecase") {
                    let typed = String::from_utf8_lossy(self.prompt.line());
                    if let (false, Ok(text)) = (
                        typed.chars().any(char::is_uppercase),
                        std::str::from_utf8(&more),
                    ) {
                        more = text.to_lowercase().into_bytes();
                    }
                }
                self.prompt.insert(&more);
            }
            return true;
        }
        let (forward, down) = (b == 7, self.asking == Some(b'/'));
        if forward == down {
            // The search goes on from there.
            let start = self.search_start.replace(shown);
            if self.preview().is_none() {
                self.search_start = start;
            }
        } else if let Ok(there) = self.search_with(&re, shown, down, false, 1) {
            // It starts where this match is the first one.
            self.search_start = Some(match self.step(there, down) {
                Some(before) => before,
                None if down => Pos::new(0, 0),
                None => Pos::new(there.row, usize::MAX),
            });
        }
        true
    }

    pub(crate) fn columns(&self) -> Columns {
        let tabstop = self.editor.num("tabstop");
        Columns {
            tabstop: if tabstop == 0 { PLAIN.tabstop } else { tabstop },
            // A tab that has characters of its own is as wide as without list.
            list: self.editor.flag("list") && self.list_chars().tab.is_none(),
        }
    }

    pub(crate) fn fill_chars(&self) -> FillChars {
        // The option takes no value that has a mistake.
        FillChars::parse(self.editor.value("fillchars")).unwrap_or(FillChars {
            vert: '|',
            eob: '~',
            lastline: '@',
        })
    }
    pub(crate) fn list_chars(&self) -> ListChars {
        ListChars::parse(self.editor.value("listchars")).unwrap_or_default()
    }
    /// The rows of the lines that are on the screen, and where the cursor is.
    pub(crate) fn text_rows(&self, here: Pos, selecting: bool) -> (Vec<Painted>, (usize, usize)) {
        let height = self.height;
        let rows = self.rows();
        let relative = self.editor.flag("relativenumber");
        let display = self.editor.value("display");
        let has = |name: &[u8]| display.split(|&b| b == b',').any(|part| part == name);
        let (truncated, last_line) = (has(b"truncate"), has(b"lastline"));
        let numbered = self.editor.numbered();
        let found = self.found_on_screen(height, here);
        let typing = self.typed_search().is_some();
        let asked = self.editor.question();
        let number = self.number_width();
        // Vim's reference manual, cursorline: a selection can be seen better without it.
        let underlined = self.editor.flag("cursorline") && self.anchor.is_none();
        let block = self.block();
        let chars = self.list_chars();
        let list = Some(&chars).filter(|_| self.editor.flag("list"));
        let fill = self.fill_chars();
        let mut end = [0; 4];
        let mut out: Vec<Painted> = Vec::with_capacity(height);
        let mut cursor = (1, 1);
        let mut row = self.top;
        while out.len() < height {
            if row > self.end() {
                out.push(Painted {
                    text: fill.eob.encode_utf8(&mut end).as_bytes().to_vec(),
                    cells: 1,
                });
                continue;
            }
            let text = self.line(row);
            let skip = if row == self.top { self.skip } else { 0 };
            let mut room = height - out.len();
            let tall = self.tall(row).saturating_sub(skip);
            let cut = tall > room && row > self.top && here.row != row;
            if cut && !(truncated || last_line) {
                let last = fill.lastline.encode_utf8(&mut end);
                out.resize(height, self.marks(last.as_bytes(), 1, number));
                break;
            }
            room -= usize::from(cut && truncated);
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
            let signs = self.sign_width();
            // Text above the screen shows as <<<, from the first column on. Measured: the number
            // of the cursor's line stays in front of it where the others are relative.
            let kept = match relative && numbered && signs == 0 && row == self.pos.row {
                true => row.to_string().len(),
                false => 0,
            };
            let above = if rows.wrap && from > 0 { 3 } else { 0 };
            let aside = match rows.marked(text) {
                0 => above.min(signs + number - kept.min(number)),
                _ => 0,
            };
            let mark = |i: usize, col: usize, cells: usize| {
                let asked = asked.is_some_and(|((asked, from), (_, to), _)| {
                    asked == row && (from..to).contains(&i)
                });
                if asked || selected(i, col, cells) {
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
            };
            let mut painted = render(&rows, list, text, from, room, above - aside, mark);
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
                    let num = match i + if kept > 0 { 0 } else { skip } {
                        0 => &num.as_bytes()[num.len() - number..],
                        _ => &blank,
                    };
                    line.text.splice(0..0, num.iter().copied());
                    line.cells += number;
                }
            }
            for line in painted.iter_mut().filter(|_| signs > 0) {
                line.text.splice(0..0, vec![b' '; signs]);
                line.cells += signs;
            }
            if aside > 0 {
                painted[0].text[kept..kept + aside].fill(b'<');
            }
            if let Some(sign) = self.line_sign() {
                for line in &mut painted {
                    line.text.insert(0, sign);
                    line.cells += 1;
                }
            }
            if underlined && row == here.row {
                for line in &mut painted {
                    let left = self.width().saturating_sub(line.cells);
                    line.text.resize(line.text.len() + left, b' ');
                    line.text.splice(0..0, *b"\x1b[4m");
                    line.text.extend(b"\x1b[24m");
                    line.cells += left;
                }
            }
            if row == here.row {
                let (down, col) = self.cell(&rows, here);
                cursor = (out.len() + down + 1, col + 1);
            }
            if room > 0 {
                out.extend(painted);
            }
            let last = fill.lastline.encode_utf8(&mut end);
            if cut && truncated {
                out.push(self.marks(last.as_bytes(), 3, 0));
            } else if let Some(last) = out.last_mut().filter(|_| cut) {
                let lastline = fill.lastline.to_string();
                let left = self.width().saturating_sub(3);
                last.text = clip(&last.text, left);
                let short = left.saturating_sub(last.cells);
                last.text.resize(last.text.len() + short, b' ');
                let more = lastline.repeat(self.width() - left);
                last.text.extend(more.bytes());
                last.cells = self.width();
            }
            row += 1;
        }
        (out, cursor)
    }

    /// Where the cursor is on the screen, from the row where its line starts.
    pub(crate) fn cell(&self, rows: &Rows, here: Pos) -> (usize, usize) {
        let col = self.cursor_column(rows, here);
        let number = self.margin();
        let skip = if here.row == self.top { self.skip } else { 0 };
        match rows.wrap {
            true => (
                (col / rows.width).saturating_sub(skip),
                number + col % rows.width,
            ),
            false => (0, number + col.saturating_sub(self.left)),
        }
    }

    /// Where the cursor is in its line: at the end of a tab, and at the start of any other
    /// character.
    pub(crate) fn cursor_column(&self, rows: &Rows, here: Pos) -> usize {
        let line = self.line(here.row);
        match self.inserting {
            true => rows.place(line, here.col).start,
            false => rows.column(line, here.col),
        }
    }

    /// Rows that show that a line does not fit.
    fn marks(&self, mark: &[u8], count: usize, indent: usize) -> Painted {
        let count = count.min(self.width() - indent);
        Painted {
            text: [vec![b' '; indent], mark.repeat(count)].concat(),
            cells: indent + count,
        }
    }

    pub fn frame(&mut self, rows: usize, cols: usize) -> (Vec<Vec<u8>>, usize, usize) {
        let rows = rows.max(1);
        let cols = cols.max(1);
        self.screen = (rows, cols);
        self.editor.set_screen(rows);
        self.editor.cols = Some(cols);
        self.fit();
        self.editor.mode = match (self.asking, self.inserting, self.anchor) {
            (Some(_), ..) => "c",
            (_, true, _) if self.insertion.replacing() => "R",
            (_, true, _) => "i",
            (_, _, Some((_, Shape::Lines))) => "V",
            (_, _, Some((_, Shape::Block))) => "\x16",
            (_, _, Some(_)) => "v",
            _ => "n",
        };

        // While a search is typed, the screen shows where it goes.
        let shown = self.preview();
        if shown.is_some() {
            self.previewed = Some((self.top, self.skip));
        }
        let here = shown.unwrap_or(self.pos);
        let mut drawn = self.draw(here);
        self.draw_matches(&mut drawn);
        if self.inserting && self.completing().is_some() {
            drawn.ruler = None;
        }
        let Drawn {
            mut lines,
            mut cursor,
            corner,
            ruler,
        } = drawn;
        lines.resize(rows, Vec::new());
        let names = match self.asking {
            Some(b':') if rows > 1 && self.editor.flag("wildmenu") => self.prompt.names(cols),
            _ => None,
        };
        if self.asking == Some(b':') && self.pager.is_none() {
            if let Some(covered) = self.prompt.listing.as_ref().or(self.covered.as_ref()) {
                let mut screen: Vec<_> = covered.iter().map(|t| clip(t, cols)).collect();
                screen.resize(rows, Vec::new());
                let cursor = self.last_row(&mut screen[rows - 1], &ruler, (rows, cols));
                let mut cursor = cursor.unwrap_or((rows, 1));
                let listed = self.prompt.listing.is_some();
                if names.is_some() || listed && self.prompt.raised {
                    screen.remove(0);
                    match names {
                        // It gets a row of its own, and the line stays where that puts it.
                        Some(names) => screen.insert(rows - 2, names),
                        None => {
                            screen.push(Vec::new());
                            cursor.0 -= 1;
                        }
                    }
                    self.prompt.raised = true;
                }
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
            let mut screen = pager.screen(&self.drawn, rows, cols);
            let prompt = match self.editor.picks() && pager.is_at_end() {
                true => [bu_lines::PICK, &self.picked].concat(),
                false => pager.prompt().to_owned(),
            };
            screen.push(one_row(prompt.as_bytes(), 0, cols));
            return (screen, rows, prompt.len().min(cols - 1) + 1);
        }
        self.drawn = lines[..rows - 1].to_vec();
        if let Some(names) = names {
            lines[rows - 2] = names;
        }
        if self.asking == Some(TEXT) {
            // The lines that were typed push the text up.
            let mut screen = std::mem::take(&mut self.drawn);
            for line in &self.gathered.1 {
                let line = &with_carets(line);
                let wide = PLAIN.width(line).max(1).div_ceil(cols);
                screen.extend((0..wide).map(|row| one_row(line, row * cols, cols)));
            }
            lines.splice(..rows - 1, screen.drain(screen.len() + 1 - rows..));
        }
        if let Some(sign) = self.insertion.sign().filter(|_| self.inserting) {
            // A screen of one row with tab pages has no row for the text.
            if let Some(line) = lines.get_mut(cursor.0 - 1) {
                put_sign(line, cursor.1 - 1, &with_carets(sign));
            }
        }
        let shown = self.show_match.take();
        self.matched = shown.is_some();
        if let Some(pos) = shown {
            if (self.top..=self.bottom()).contains(&pos.row) {
                let (row, col) = self.text_rows(pos, true).1;
                cursor = (corner.0 + row, corner.1 + col);
            }
        }
        if let Some(at) = self.last_row(&mut lines[rows - 1], &ruler, (rows, cols)) {
            cursor = at;
        }
        (lines, cursor.0, cursor.1)
    }

    /// The name for the terminal's window: the file, what is special about it, and its folder.
    /// Vim's reference manual, title.
    pub(crate) fn title(&self) -> Option<Vec<u8>> {
        const NAMED: [&str; 8] = [
            "xterm",
            "screen",
            "tmux",
            "rxvt",
            "alacritty",
            "foot",
            "kitty",
            "konsole",
        ];
        let term = self.editor.value("term");
        let known = NAMED.iter().any(|name| term.starts_with(name.as_bytes()));
        if !self.editor.flag("title") || !known {
            return None;
        }
        let name = self.editor.current_name();
        let mut title = match name {
            b"" => b"[No Name]".to_vec(),
            _ => name[name.iter().rposition(|&b| b == b'/').map_or(0, |at| at + 1)..].to_vec(),
        };
        let locked = !self.editor.flag("modifiable");
        title.extend(
            match (self.editor.buffer.modified(), self.editor.readonly()) {
                (true, _) if locked => &b" -+"[..],
                (true, _) => b" +",
                _ if locked => b" -",
                (false, true) => b" =",
                (false, false) => b"",
            },
        );
        if !name.is_empty() {
            let whole = bu_lines::absolute(name);
            let folder = &whole[..whole.iter().rposition(|&b| b == b'/').unwrap_or(0)];
            let home = std::env::var_os("HOME")
                .unwrap_or_default()
                .into_encoded_bytes();
            let below = folder.strip_prefix(&home[..]).filter(|_| home.len() > 1);
            let folder = match below {
                Some(rest) if rest.is_empty() || rest.starts_with(b"/") => [b"~", rest].concat(),
                _ => folder.to_vec(),
            };
            title.extend([b" (", &folder[..], b")"].concat());
        }
        title.extend(b" - vi");
        Some(title)
    }

    /// Fill the last line of the screen. Returns where the cursor is if it is there.
    fn last_row(
        &self,
        status: &mut Vec<u8>,
        ruler: &Option<Ruler>,
        (rows, cols): (usize, usize),
    ) -> Option<(usize, usize)> {
        let mut pending = self.pending();
        // The note about a paste takes the place of the line that it goes into.
        let noted = self.message == crate::PASTING.as_bytes();
        if let Some(c) = self.asking.filter(|_| !noted) {
            let sign = usize::from(c != TEXT);
            let column = PLAIN.width(&with_carets(self.prompt.before_cursor())) + sign;
            let shift = (column + 1).saturating_sub(cols);
            let mut text = vec![c; sign];
            text.extend_from_slice(self.prompt.before_cursor());
            // Ctrl-V and Ctrl-R show that they wait for a key.
            text.extend_from_slice(self.prompt.waiting());
            let shown = text.len() - sign;
            let rest = self.prompt.line().get(shown..);
            text.extend_from_slice(rest.unwrap_or_default());
            *status = one_row(&with_carets(&text), shift, cols);
            return Some((rows, column - shift + 1));
        }
        let question = self.editor.question().map(|(.., replacement)| {
            let text = [b"replace with ", replacement, b" (y/n/a/q/l/^E/^Y)?"].concat();
            let room = cols.saturating_sub(if ruler.is_some() { 29 } else { 12 });
            match PLAIN.width(&text) > room && room > 3 {
                true => cut_middle(&text, room, (room - 3) / 2),
                false => text,
            }
        });
        if question.is_some() {
            pending.clear();
        } else if rows < 2 {
            return None;
        }
        if self.anchor.is_some() && !self.message.is_empty() {
            pending.clear();
        }
        let mode = self.mode();
        let msg = match (&question, self.message.is_empty()) {
            (Some(question), _) => question.into(),
            (_, true) => mode.as_bytes().into(),
            (_, false) => self.short_message(),
        };
        let keys = ruler.as_ref().map_or(cols + 1, |ruler| ruler.start(cols));
        let shown = self.clipped && question.is_none() && !self.message.is_empty();
        let room = match shown && self.editor.flag("showcmd") && cols >= 36 {
            true => keys.saturating_sub(if ruler.is_some() { 10 } else { 12 }),
            false => cols,
        };
        *status = one_row(&with_carets(&msg), 0, room);
        if !self.counted.is_empty() && question.is_none() && !self.message.is_empty() {
            // Which match it is comes at the right end of the room for messages.
            let room = ruler.as_ref().map_or(cols, |ruler| ruler.start(cols) + 1);
            let keys = if self.editor.flag("showcmd") {
                13
            } else if ruler.is_some() {
                3
            } else {
                2
            };
            let end = room.saturating_sub(keys);
            let start = end.saturating_sub(self.counted.len());
            *status = one_row(status, 0, start);
            status.resize(status.len() + start - PLAIN.width(status), b' ');
            status.extend(self.counted.bytes());
        }
        let cursor = question
            .is_some()
            .then_some((rows, PLAIN.width(&msg).min(cols - 1) + 1));
        // view/suite readonly: reserve 18 columns for position and progress.
        let used = PLAIN.width(status);
        let Some(ruler) = ruler else {
            if !pending.is_empty() && used + 11 < cols {
                status.resize(status.len() + cols - 11 - used, b' ');
                status.extend(pending.bytes());
            }
            return cursor;
        };
        let start = ruler.start(cols);
        if used + ruler.space < cols || cols < 36 && used < cols.div_ceil(2) {
            // The keys of a command that is not complete have 11 columns before that.
            if !pending.is_empty() && used + 10 <= start {
                status.resize(status.len() + start - 10 - used, b' ');
                status.extend(format!("{pending:<10}").bytes());
            } else {
                status.resize(status.len() + start - used, b' ');
            }
            // On a narrow screen the parts of the ruler are closer.
            let gap = (cols - start).saturating_sub(4).min(14);
            status.extend(ruler.show(gap));
            if cols < 36 {
                *status = one_row(status, 0, cols - 1);
            }
        }
        cursor
    }

    /// Where the cursor is in the text, and which part of it the screen shows.
    pub(crate) fn ruler(&self, here: Pos) -> Ruler {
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
        Ruler {
            location,
            progress,
            place: (row, column),
            space: 18,
            own: None,
        }
    }
}

/// The first cells of a line and the last ones, with dots for those between them.
pub(crate) fn cut_middle(text: &[u8], room: usize, start: usize) -> Vec<u8> {
    let width = PLAIN.width(text);
    let end = one_row(text, width + 3 + start - room, width);
    [&one_row(text, 0, start), &b"..."[..], &end].concat()
}

/// Where the cursor is in a text, and which part of it a window shows.
pub(crate) struct Ruler {
    location: String,
    pub progress: String,
    /// The line of the cursor, and its column from 1.
    pub place: (usize, usize),
    /// How many columns the ruler takes at the end of a row.
    pub space: usize,
    /// What rulerformat makes of it.
    pub own: Option<Vec<u8>>,
}

impl Ruler {
    /// The column where it starts in a row of some width.
    pub(crate) fn start(&self, width: usize) -> usize {
        width.saturating_sub(self.space).max(width.div_ceil(2))
    }
    pub(crate) fn show(&self, gap: usize) -> Vec<u8> {
        let Self {
            location, progress, ..
        } = self;
        if let Some(own) = &self.own {
            return own.clone();
        }
        if location.len() >= gap && gap < 14 {
            // On a narrow screen there is no room for the second part.
            return location.clone().into_bytes();
        }
        format!("{location:<gap$.gap$}{progress}").into_bytes()
    }
}

/// The windows as the screen shows them.
#[derive(Default)]
pub(crate) struct Drawn {
    pub lines: Vec<Vec<u8>>,
    /// Where the cursor is, and what is above and to the left of its window.
    pub cursor: (usize, usize),
    pub corner: (usize, usize),
    /// What the last row of the screen shows.
    pub ruler: Option<Ruler>,
}

/// The part of a drawn row that fits in some columns, with a blank for a character that is cut.
/// Its marks take none.
pub(crate) fn clip(row: &[u8], cols: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(row.len());
    let (mut rest, mut used) = (row, 0);
    while let Some(unit) = rest.units().next() {
        if rest.starts_with(b"\x1b[") {
            let end = rest
                .iter()
                .position(|&b| b == b'm')
                .map_or(rest.len(), |i| i + 1);
            out.extend_from_slice(&rest[..end]);
            rest = &rest[end..];
            continue;
        }
        let cells = PLAIN.cells(unit, used);
        if used + cells <= cols {
            out.extend_from_slice(&rest[..unit.width()]);
        } else {
            out.resize(out.len() + cols.saturating_sub(used), b' ');
        }
        used += cells;
        rest = &rest[unit.width()..];
    }
    out
}
