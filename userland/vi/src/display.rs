//! Horizontal scrolling keeps a long line and its cursor together.
//! Number field and ruler placement follow the vi and view captures.
use crate::beyond::{layers, Inside, Piece};
use crate::complete::covered as with;
use crate::edit::{Visual, ESCAPE, TEXT};
use crate::motion::{next, Pos, Shape};
use crate::pager::{folded, Pager};
use crate::paint::{dressed, Behind, Concealed, Layers, Places};
use crate::rows::Rows;
use crate::status;
use bu_bytes::{ByteSlice, Unit};
use bu_lines::colors::{Look, Part};
use bu_lines::{coded, settings::FillChars, Columns, ListChars, Pattern, Stops};
use bu_screen::Key;
use std::{borrow::Cow, cell::RefCell, cmp::Ordering};

pub(crate) const PLAIN: Columns = Columns {
    tabstop: Stops::EIGHT,
    list: false,
};

/// The most steps of a search that only shows where a pattern matches, for a tenth of a
/// second or so.
const SHOWN: usize = 4_000_000;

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
    /// The columns of a row where lines do not fold.
    wide: usize,
    /// The column that the window starts with.
    first: usize,
    shown: Look,
    behind: &'a Behind,
    /// The columns where text that is above the screen shows as <.
    hidden: usize,
    /// How many cells the row has fewer than its columns, as text in it is concealed.
    gone: usize,
    /// What stands in the last cell of a line that goes on, where lines do not fold.
    extends: Option<char>,
}

/// A row of the screen, and how many of its cells have something.
#[derive(Clone, Default)]
pub(crate) struct Painted {
    pub text: Vec<u8>,
    pub cells: usize,
}
impl Painted {
    /// Put something that has its own room before the row.
    fn put_before(&mut self, text: Vec<u8>, cells: usize) {
        self.text.splice(0..0, text);
        self.cells += cells;
    }
}

impl Painter<'_> {
    /// Go to the next cell. Returns whether there is one.
    fn next(&mut self) -> bool {
        if self.col < self.edge {
            return true;
        }
        self.turn(Look::NONE);
        if !self.rows.wrap || self.out.len() == self.most {
            return false;
        }
        self.begin();
        true
    }

    /// Start one more row below the text of a line.
    fn go_below(&mut self, marks: bool) -> bool {
        if self.behind.goes_on(self.col) {
            while self.col < self.edge && self.put(b" ", 1, Layers::default()) {}
        }
        self.turn(Look::NONE);
        if self.out.len() == self.most {
            return false;
        }
        self.col = self.edge;
        match marks {
            true => self.begin(),
            false => {
                self.edge += self.wide;
                self.out.push(Painted::default());
            }
        }
        true
    }
    /// Put a text that is not a part of the line, from one of its cells on. For one inside the
    /// line, `inside` says whether the line has more after it. Returns whether there was room.
    fn put_text(&mut self, text: &[u8], look: Look, mut skip: usize, inside: Option<bool>) -> bool {
        for (at, unit) in text.unit_indices() {
            let cells = self.rows.columns.cells(unit, 0);
            let own = &text[at..at + unit.width()];
            if skip > 0 {
                skip = skip.saturating_sub(cells);
                continue;
            }
            if self.col + cells > self.edge && self.col < self.edge {
                // Half of a wide character.
                if !self.put(b">", 1, layers(self.behind.nothing)) || !self.rows.wrap {
                    return false;
                }
            }
            let goes_on = inside.is_some_and(|more| more || at + own.len() < text.len());
            if let Some(c) = self.extends.filter(|_| goes_on && cells == 1) {
                // Measured: a character of two cells that ends at the edge stays there.
                if self.col + 1 == self.edge {
                    let look = layers(self.behind.nothing);
                    return self.put(c.encode_utf8(&mut [0; 4]).as_bytes(), 1, look);
                }
            }
            if !self.put(own, cells, layers(look)) {
                return false;
            }
        }
        true
    }
    /// Put the texts that are inside the line before some bytes, which start after a column.
    /// The first ones can be before what the window shows. `more` says whether the line goes on
    /// after them.
    fn put_inside(&mut self, from: usize, to: usize, start: usize, more: bool) -> bool {
        let rows = self.rows;
        let mut skip = self.first.saturating_sub(start);
        if rows.wrap {
            // The marks at the start of the rows between are no part of the texts.
            let wide = self.wide.max(1);
            let marks = (self.first / wide).saturating_sub(start.div_ceil(wide).max(1));
            skip = skip.saturating_sub(marks * self.lead.1);
        }
        let own = |own: &&Inside| (from..to).contains(&own.at);
        let mut texts = rows.inside.iter().filter(own).peekable();
        while let Some(own) = texts.next() {
            let more = more || texts.peek().is_some();
            if skip < own.cells && !self.put_text(&own.text, own.look, skip, Some(more)) {
                return false;
            }
            skip = skip.saturating_sub(own.cells);
        }
        true
    }
    /// Put what stands after a line. Lines that do not fold have only the texts below them in
    /// rows of their own.
    fn put_tail(&mut self, tail: &[Piece]) {
        let mut out = false;
        for piece in tail {
            match piece.fresh {
                Some(marks) if self.go_below(marks) => out = false,
                Some(_) => return,
                None => {}
            }
            let mut blank = piece.blank;
            while !out && blank > 0 {
                out = self.col >= self.edge && !self.rows.wrap
                    || !self.put(b" ", 1, Layers::default());
                blank -= 1;
            }
            out = out || !self.put_text(&piece.text, piece.look, 0, None);
        }
    }

    /// Start a row, with what showbreak puts there.
    fn begin(&mut self) {
        self.gone = 0;
        self.col = self.edge;
        self.edge += self.rows.width;
        self.out.push(Painted::default());
        if self.col > 0 && self.lead.1 > 0 {
            let lead = dressed(self.behind.nothing, &self.lead.0);
            self.col += self.fill(&lead, self.lead.1);
        }
    }
    /// Add a text to the row that has some cells, or as much of one as the row has room for.
    /// Nothing else adds to a row. Returns how many cells it took.
    fn fill(&mut self, text: &[u8], cells: usize) -> usize {
        let Some(row) = self.out.last_mut() else {
            return 0;
        };
        let room = self.rows.width.saturating_sub(row.cells);
        match cells <= room {
            true => row.text.extend_from_slice(text),
            // Half of a wide character.
            false => row.text.extend(std::iter::repeat_n(b'>', room)),
        }
        row.cells += cells.min(room);
        cells.min(room)
    }

    fn turn(&mut self, look: Look) {
        if self.shown != look {
            if let Some(row) = self.out.last_mut() {
                if self.shown != Look::NONE {
                    row.text.extend_from_slice(b"\x1b[m");
                }
                if look != Look::NONE {
                    look.turn(&mut row.text);
                }
            }
            self.shown = look;
        }
    }

    /// Put a character in one more cell of the row, which has no column for it. Returns whether
    /// there was room.
    fn add(&mut self, text: &[u8]) -> bool {
        let done = self.col < self.edge && self.fill(text, 1) > 0;
        if done && !self.rows.wrap {
            self.edge -= 1;
        }
        done
    }
    /// Put the sign for concealed text, which can be wider than the columns that it stands for.
    fn put_sign(&mut self, text: &[u8], cells: usize, columns: usize, look: Layers) -> bool {
        if !self.put(text, cells, look) {
            return false;
        }
        self.col -= cells - columns;
        if !self.rows.wrap {
            self.edge -= cells - columns;
        }
        true
    }
    /// Go over some cells that show nothing.
    fn skip(&mut self, mut cells: usize) -> bool {
        while cells > 0 {
            if !self.next() {
                return false;
            }
            let some = cells.min(self.edge - self.col);
            self.col += some;
            self.gone += some;
            if !self.rows.wrap {
                // What comes after it moves to the left, and more of the line is seen.
                self.edge += some;
            }
            cells -= some;
        }
        true
    }
    /// Put a character in some cells of one row.
    fn put(&mut self, text: &[u8], cells: usize, look: Layers) -> bool {
        if !self.next() {
            return false;
        }
        let hidden = self.col < self.hidden;
        self.turn(match hidden {
            true => self.behind.nothing,
            false => self.behind.at(self.col, look),
        });
        match hidden {
            true => self.fill(&vec![b'<'; cells], cells),
            false => self.fill(text, cells),
        };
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
    behind: &Behind,
    concealed: &[Concealed],
    tail: impl Fn(usize) -> Vec<Piece>,
    look: impl Fn(usize, usize, usize) -> Layers,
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
        wide: rows.width,
        first: from,
        shown: Look::NONE,
        behind,
        hidden: from + hidden,
        gone: 0,
        extends: list.filter(|_| !rows.wrap).and_then(|chars| chars.extends),
    };
    let mut concealed = concealed.iter().copied().peekable();
    // The last concealed part that something was put for.
    let mut stood = None;
    paint.begin();
    let nothing = |own: Layers| Layers {
        text: behind.nothing,
        ..own
    };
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
    // The column after the last character.
    let mut ended = 0;
    // Whether a mark stands for the last character.
    let mut replaced = false;
    // How the last character is selected.
    let mut selected = Look::NONE;
    for (place, unit) in rows.from(line, from) {
        if place.end <= from && (place.end < from || place.cells > 0) {
            ended = place.end;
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
        if !rows.wrap && !paint.next() {
            return paint.out;
        }
        replaced = false;
        if !rows.inside.is_empty() && !paint.put_inside(place.at, place.at + 1, ended, true) {
            return paint.out;
        }
        ended = place.end;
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
            // Measured: the rest of a row before a word that did not fit is selected with the blank
            // before it.
            let selected = if at_edge { Look::NONE } else { selected };
            let own = Layers {
                selected,
                ..Layers::default()
            };
            if !paint.put(filler, 1, nothing(own)) {
                return paint.out;
            }
        }
        // The texts before it can have filled the row.
        if !rows.wrap && !paint.next() {
            return paint.out;
        }
        while concealed.next_if(|own| own.to <= place.at).is_some() {}
        if let Some(own) = concealed.peek().filter(|own| own.from <= place.at) {
            let mut left = place.end - paint.col.max(place.start);
            if let Some(sign) = own.sign.filter(|_| stood != Some(own.number)) {
                let cells = bu_lines::width_of(sign).clamp(1, 2) as usize;
                let text = sign.encode_utf8(&mut utf8).as_bytes();
                let look = Layers {
                    text: behind.concealed,
                    ..Layers::default()
                };
                if !paint.put_sign(text, cells, cells.min(left), look) {
                    return paint.out;
                }
                left -= cells.min(left);
            }
            stood = Some(own.number);
            replaced = true;
            if !paint.skip(left) {
                return paint.out;
            }
            continue;
        }
        stood = None;
        let before = paint.col.saturating_sub(place.start);
        let mut wanted = look(place.at, place.start, place.cells);
        selected = wanted.selected;
        let stands = list.as_ref().and_then(|list| list.blank(place.at, unit));
        // What is shown in one piece, or a cell at a time where it can go on in the next row.
        let more = place.end > paint.edge || place.at + unit.width() < line.len();
        let sides = list.as_ref().filter(|_| !rows.wrap).map(|list| list.chars);
        let first = sides.and_then(|chars| chars.precedes);
        let cells: Vec<char> = if let Some(c) = first.filter(|_| from > 0 && paint.col == from) {
            // The line goes on at the left.
            let mut cells = vec![' '; place.cells];
            cells[before] = c;
            replaced = true;
            wanted.text = behind.nothing;
            cells
        } else if let Some(c) = paint.extends.filter(|_| more && place.end >= paint.edge) {
            let mut cells = vec![' '; place.cells];
            cells[paint.edge - 1 - place.start] = c;
            replaced = true;
            wanted.text = behind.nothing;
            cells
        } else if let Some(code) = coded(unit) {
            wanted.text = behind.special;
            code.chars().collect()
        } else if let Some(c) = stands {
            wanted.text = behind.special;
            vec![c]
        } else {
            match unit {
                Unit::Scalar('\t') if !rows.columns.list => {
                    let chars = list.as_ref().and_then(|list| list.chars.tab);
                    if chars.is_some() {
                        wanted.text = behind.special;
                    }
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
                    wanted.text = behind.special;
                    vec!['^', char::from(c as u8 ^ 0x40)]
                }
                _ if before > 0 || !rows.wrap && place.end > paint.edge => {
                    // Half of a wide character at a side of the screen.
                    let half = if before > 0 { '<' } else { '>' };
                    wanted.text = behind.nothing;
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
        let tab = unit == Unit::Scalar('\t');
        for (cell, c) in cells.into_iter().enumerate().skip(before) {
            if behind.block && tab {
                // A block can start or end in a tab.
                wanted.selected = look(place.at, place.start + cell, 1).selected;
            }
            if !paint.put(c.encode_utf8(&mut utf8).as_bytes(), 1, wanted) {
                return paint.out;
            }
            // Measured: a tab has the cells too that concealed text left.
            let more = if tab && !rows.columns.list {
                std::mem::take(&mut paint.gone)
            } else {
                0
            };
            for _ in 0..more {
                let fill = match cell + 1 < place.cells {
                    true => list
                        .as_ref()
                        .and_then(|list| list.chars.tab)
                        .map_or(' ', |tab| tab.1),
                    false => ' ',
                };
                if !paint.add(fill.encode_utf8(&mut utf8).as_bytes()) {
                    break;
                }
            }
        }
        while paint.col < place.end && paint.col + 1 < paint.edge {
            // The rest of a row before a word that did not fit.
            paint.put(b" ", 1, wanted);
        }
    }
    let chars = list.as_ref().map(|list| list.chars);
    let before = chars.and_then(|chars| chars.precedes);
    let end = chars.and_then(|chars| chars.eol);
    if !rows.inside.is_empty() {
        paint.put_inside(line.len(), usize::MAX, ended, end.is_some());
    }
    if let Some(c) = end
        .and(before)
        .filter(|_| from > 0 && !rows.wrap && paint.col == from)
    {
        // Measured: a line that ends at the left of the window shows only that.
        let own = look(line.len(), paint.col, 1);
        paint.put(c.encode_utf8(&mut utf8).as_bytes(), 1, nothing(own));
    } else if let Some(c) = end {
        let own = look(line.len(), paint.col, 1);
        paint.put(c.encode_utf8(&mut utf8).as_bytes(), 1, nothing(own));
    } else if paint.col < paint.edge {
        // The end of a line that is selected, or that a match goes over.
        let own = look(line.len(), paint.col, 1);
        let ends = own.selected != Look::NONE && !behind.block;
        // Measured: an empty line shows nothing of a block.
        if ends || line.is_empty() && own.over != Look::NONE {
            paint.put(b" ", 1, own);
        }
        while behind.free.is_some_and(|last| paint.col <= last) && paint.col < paint.edge {
            let own = look(line.len(), paint.col, 1);
            paint.put(b" ", 1, own);
        }
    }
    paint.put_tail(&tail(paint.col));
    if behind.goes_on(paint.col) {
        while paint.col < paint.edge {
            paint.put(b" ", 1, Layers::default());
        }
    }
    paint.turn(Look::NONE);
    paint.out
}

/// Text that is on one row, such as a message, from a column on.
pub(crate) fn one_row(text: &[u8], from: usize, width: usize) -> Vec<u8> {
    let rows = Rows::plain(width);
    let plain = Behind::default();
    let mut painted = render(
        &rows,
        None,
        text,
        from,
        1,
        0,
        &plain,
        &[],
        |_| Vec::new(),
        |_, _, _| Layers::default(),
    );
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

/// Text that was typed: an Escape in it is no look, and shows as control characters do too.
pub(crate) fn typed_text(text: &[u8]) -> Vec<u8> {
    let parts: Vec<_> = text.split(|&b| b == ESCAPE).map(with_carets).collect();
    parts.join(&b"^["[..])
}

/// The cell of a text at which each of its rows starts, on a screen of some width. A character
/// of two cells that does not fit goes to the next row, and one of a control character can have
/// its two on two rows. A text that ends with a full row has an empty one for the cursor.
pub(crate) fn row_starts(text: &[u8], cols: usize) -> Vec<usize> {
    let (mut starts, mut column, mut start) = (vec![0], 0, 0);
    for (at, unit) in text.unit_indices() {
        let cells = PLAIN.cells(unit, column);
        if text[at] >= 0x80 && cells == 2 && column > start && column + cells > start + cols {
            start = column;
            starts.push(start);
        }
        column += cells;
        while column >= start + cols {
            start += cols;
            starts.push(start);
        }
    }
    starts
}

/// A typed text on as many rows as it takes.
pub(crate) fn wrapped(text: &[u8], cols: usize) -> Vec<Vec<u8>> {
    let text = &typed_text(text);
    let wide = PLAIN.width(text).max(1);
    let starts = row_starts(text, cols).into_iter();
    let rows = starts.filter(|&start| start < wide);
    rows.map(|start| one_row(text, start, cols)).collect()
}

/// The line that is typed at the bottom of the screen.
struct TypedLine {
    /// Its text with its sign.
    text: Vec<u8>,
    /// The cells at which the signs of control characters start.
    signs: Vec<usize>,
    /// The cell of the text at which each row of the screen starts.
    starts: Vec<usize>,
    /// The row and the column of the cursor there.
    cursor: (usize, usize),
}

/// A drawn row without its looks.
pub(crate) fn bare(row: &[u8]) -> Vec<u8> {
    let mut parts = row.split(|&b| b == ESCAPE);
    let mut text = parts.next().unwrap_or_default().to_vec();
    for part in parts {
        let end = part.iter().position(|&b| b == b'm');
        text.extend_from_slice(&part[end.map_or(part.len(), |at| at + 1)..]);
    }
    text
}

/// A number for how a cell of a drawn row looks: the signs of ECMA-48's SGR, then the two colors.
pub(crate) fn look_at(row: &[u8], col: usize) -> usize {
    let (mut signs, mut colors) = (0, [0, 0]);
    let (mut rest, mut used) = (row, 0);
    while let Some(unit) = rest.units().next() {
        if let Some(sign) = rest.strip_prefix(b"\x1b[") {
            let end = sign.iter().position(|&b| b == b'm').unwrap_or(sign.len());
            let number = |part: &[u8]| {
                let text = std::str::from_utf8(part).unwrap_or_default();
                text.parse::<u8>().map_or(0, usize::from)
            };
            let mut codes = sign[..end].split(|b| matches!(b, b';' | b':')).map(number);
            while let Some(code) = codes.next() {
                let mut color = || match codes.next() {
                    Some(5) => 1 + codes.next().unwrap_or(0),
                    Some(2) => {
                        let mut next = || codes.next().unwrap_or(0);
                        1 << 24 | next() << 16 | next() << 8 | next()
                    }
                    _ => 0,
                };
                match code {
                    0 => (signs, colors) = (0, [0, 0]),
                    1..=9 => signs |= 1 << code,
                    22 => signs &= !0b110,
                    23..=29 => signs &= !(1 << (code - 20)),
                    30..=37 => colors[0] = code - 29,
                    40..=47 => colors[1] = code - 39,
                    90..=97 => colors[0] = code - 81,
                    100..=107 => colors[1] = code - 91,
                    38 => colors[0] = color(),
                    48 => colors[1] = color(),
                    39 => colors[0] = 0,
                    49 => colors[1] = 0,
                    _ => {}
                }
            }
            rest = sign.get(end + 1..).unwrap_or_default();
            continue;
        }
        used += PLAIN.cells(unit, used);
        if used > col {
            return colors[1] << 35 | colors[0] << 10 | signs;
        }
        rest = &rest[unit.width()..];
    }
    0
}

/// How a message looks: an error, a warning, or neither.
pub(crate) fn part_of(message: &[u8]) -> Option<Part> {
    let numbered = |sign: u8| {
        let rest = message.strip_prefix(&[sign])?;
        let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
        (digits > 0 && rest.get(digits) == Some(&b':')).then_some(())
    };
    match () {
        () if numbered(b'E').is_some() => Some(Part::ErrorMsg),
        () if message.starts_with(b"Error detected while processing ") => Some(Part::ErrorMsg),
        () if message.starts_with(b"line ") && message.ends_with(b":") => {
            let row = message[5..message.len() - 1].trim_ascii_start();
            let digits = !row.is_empty() && row.iter().all(u8::is_ascii_digit);
            digits.then_some(Part::LineNr)
        }
        () if numbered(b'W').is_some() || message.starts_with(b"search hit ") => {
            Some(Part::WarningMsg)
        }
        () => None,
    }
}

/// How the titles of listings start.
const TITLES: [&[u8]; 8] = [
    b"    Name              Args",
    b"Type Name Content",
    b"mark line",
    b" jump line",
    b"change line",
    b"number changes",
    b"--- ",
    b"Tab page ",
];

/// The part of a drawn row after some columns, with the look that it has there.
fn after(row: &[u8], cols: usize) -> Vec<u8> {
    let (mut rest, mut used, mut look) = (row, 0, &b""[..]);
    while used < cols || rest.starts_with(b"\x1b[") {
        let Some(unit) = rest.units().next() else {
            break;
        };
        let end = match rest.starts_with(b"\x1b[") {
            true => {
                let end = rest.iter().position(|&b| b == b'm');
                let end = end.map_or(rest.len(), |at| at + 1);
                look = &rest[..end];
                end
            }
            false => {
                used += PLAIN.cells(unit, used);
                unit.width()
            }
        };
        rest = &rest[end..];
    }
    let plain = look.is_empty() || look == b"\x1b[m";
    [if plain { b"" } else { look }, rest].concat()
}

impl Visual {
    /// The mode, as showmode shows it, and the register that a macro goes to.
    pub(crate) fn mode(&self) -> String {
        let language = self.editor.language_shown().filter(|_| self.inserting);
        let language = language.map(|name| format!(" ({})", String::from_utf8_lossy(&name)));
        let language = language.unwrap_or_default();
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
                () if self.inserting => format!("{kind}{language}{paste}"),
                () if once => format!("({})", kind.to_ascii_lowercase()),
                () => String::new(),
            };
            let selected = match self.anchor {
                _ if self.inserting => "",
                Some((_, shape)) => {
                    let names = match shape {
                        Shape::Lines => ["VISUAL LINE", "SELECT LINE"],
                        Shape::Block => ["VISUAL BLOCK", "SELECT BLOCK"],
                        _ => ["VISUAL", "SELECT"],
                    };
                    names[usize::from(self.is_replacing_selection())]
                }
                None => "",
            };
            let mut words = vec![&kind[..], selected];
            words.retain(|word| !word.is_empty());
            match words.join(" ") {
                words if words.is_empty() => words,
                words => format!("-- {words} --"),
            }
        };
        if let Some((name, _)) = self
            .recording
            .as_ref()
            .filter(|_| self.completing().is_none())
        {
            mode += &format!("recording @{}", char::from(*name));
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
                // Measured: as without $.
                let block = match block.right {
                    usize::MAX => self.block_between(anchor, self.pos, false),
                    _ => block,
                };
                let width = block.right + 1 - block.left;
                format!("{rows}x{width}")
            }
            (Shape::Lines, _) => rows.to_string(),
            _ if rows > 1 => rows.to_string(),
            _ => {
                let line = self.line(from.row);
                let included = !self.leaves_end();
                let end = if included { next(line, to.col) } else { to.col };
                let end = end.min(line.len());
                // The end of the line counts when the selection goes up to it.
                let past = usize::from(included && to.col >= line.len());
                let steps = |&at: &usize| (at < end).then(|| next(line, at));
                let count = std::iter::successors(Some(from.col), steps).count() - 1 + past;
                let bytes = end - from.col + past;
                match count == bytes {
                    true => count.max(usize::from(included)).to_string(),
                    false => format!("{count}-{bytes}"),
                }
            }
        }
    }

    /// Where the lines on the screen match the last search, with hlsearch.
    fn found_on_screen(&self, shown: &[usize], here: Pos) -> Vec<Places> {
        let typing = self.typed_search();
        let all = self.editor.flag("hlsearch");
        if typing.is_none() && (self.unlit || !all) {
            return Vec::new();
        }
        let Some(re) = self.editor.search_again(typing.unwrap_or_default()) else {
            return Vec::new();
        };
        self.places_of(&re, shown, |at| all || at == here)
    }

    /// The lines that can be on the screen. Of a closed fold that is the first one.
    fn shown(&self) -> Vec<usize> {
        let end = self.end() + 1;
        self.lines(self.top, end).take(self.height).collect()
    }

    /// Where the lines on the screen match a pattern, as far as the matches that start at
    /// some places count.
    pub(crate) fn places_of(
        &self,
        re: &Pattern,
        shown: &[usize],
        counts: impl Fn(Pos) -> bool,
    ) -> Vec<Places> {
        re.limit(SHOWN);
        let buffer = &self.editor.buffer;
        let mut found = vec![Vec::new(); shown.len()];
        // A match that starts in the line above can begin on the screen with \zs.
        let above = self.top.checked_sub(1).filter(|&row| row > 0);
        for row in above.into_iter().chain(shown.iter().copied()) {
            let mut at = 0;
            while let Ok(Some(hit)) = re.find_from(buffer, row, at) {
                let (from, to) = (hit.from(), hit.to());
                let line = buffer.line(from.row).unwrap_or_default();
                let end = if to.row > from.row {
                    line.len()
                } else {
                    to.col
                };
                if let Ok(at) = shown.binary_search(&from.row) {
                    if counts(Pos::new(from.row, from.col)) {
                        found[at].push((from.col, end));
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

    pub(crate) fn typing_search(&self) -> bool {
        matches!(self.asking, Some(b'/' | b'?'))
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
        Columns {
            tabstop: self.editor.stops(),
            // A tab that has characters of its own is as wide as without list.
            list: self.editor.flag("list") && self.list_chars().tab.is_none(),
        }
    }

    pub(crate) fn fill_chars(&self) -> FillChars {
        // The option takes no value that has a mistake.
        FillChars::parse(self.editor.value("fillchars")).unwrap_or_default()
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
        let shown = self.shown();
        let found = self.found_on_screen(&shown, here);
        let typing = self.typed_search().is_some();
        let asked = self.editor.question();
        let number = self.number_width();
        // Vim's reference manual, cursorline: a selection can be seen better without it.
        let lined = self.editor.flag("cursorline");
        let lines = self.editor.value("cursorlineopt");
        let lined_as = |name: &[u8]| {
            lines
                .split(|&b| b == b',')
                .any(|part| part == name || part == b"both")
        };
        let (whole, number_too) = (lined_as(b"line"), lined_as(b"number"));
        let entry = self.editor.current_entry();
        // Measured: another window of the same text shows the selection too.
        // So does this one while a command line for the lines of the selection is typed.
        let own = selecting && self.anchor.is_some();
        let other = self
            .windows
            .selected
            .filter(|noted| !own && noted.0 == self.editor.number());
        let block = match other {
            Some((_, _, _, block)) => block,
            None => self.block(),
        };
        let free = self.anchor.filter(|_| selecting && self.is_free());
        let free = free.map(|(anchor, _)| self.block_between(anchor, self.pos, false).right);
        let marked = self.marked_on_screen(&shown, selecting);
        let columns = self.columns_behind(here);
        let (nothing, special) = (self.look_of(Part::NonText), self.look_of(Part::SpecialKey));
        let visual = self.look_of(Part::Visual);
        let conceal = self.look_of(Part::Conceal);
        let looks = [Part::Search, Part::CurSearch, Part::IncSearch];
        let [search, current, sought] = looks.map(|part| self.look_of(part));
        // Measured: the cell of the cursor does not look selected.
        // Under a command line it stays so.
        let place = match self.anchor {
            Some(_) => here,
            None => self.windows.left,
        };
        let at_text = selecting && (own || other.is_some());
        let cursor_at =
            (at_text && here.row == self.pos.row).then(|| self.cursor_column(&rows, place));
        let chars = self.list_chars();
        let list = Some(&chars).filter(|_| self.editor.flag("list"));
        let fill = self.fill_chars();
        let mut end = [0; 4];
        let mut out: Vec<Painted> = Vec::with_capacity(height);
        let mut cursor = (1, 1);
        let folds = self.fold_width();
        let mut nth = 0;
        let mut below = self.missing_above(self.end() + 1);
        while out.len() < height {
            let Some(&row) = shown.get(nth) else {
                if below > 0 {
                    out.extend(self.missing_rows(below.min(height - out.len())));
                    below = 0;
                    continue;
                }
                let look = self.look_of(Part::EndOfBuffer);
                let sign = fill.eob.encode_utf8(&mut end);
                // What is behind it goes on to the edge.
                let cells = if look.is_blank() { 1 } else { self.width() };
                let mut sign = sign.as_bytes().to_vec();
                sign.resize(sign.len() + cells - 1, b' ');
                let text = dressed(look, &sign);
                out.push(Painted { text, cells });
                continue;
            };
            let missing = self.missing_above(row).min(height - out.len());
            if missing > 0 {
                out.extend(self.missing_rows(missing));
                if out.len() == height {
                    break;
                }
            }
            let hidden = self.editor.closed_fold(row);
            let text = self.line(row);
            let rows = &self.with_inside(&rows, row);
            let skip = if row == self.top { self.skip } else { 0 };
            let mut room = height - out.len();
            let tall = self
                .tall(row)
                .saturating_sub(skip + self.missing_above(row));
            let cut = tall > room && row > self.top && here.row != row;
            if cut && !(truncated || last_line) {
                let last = fill.lastline.encode_utf8(&mut end);
                out.resize(height, self.marks(last.as_bytes(), 1, number));
                break;
            }
            room -= usize::from(cut && truncated);
            // The texts above the line are the first ones of its rows.
            let above = self.texts_above(row);
            if above > skip {
                let mut rows = self.text_rows_above(row, skip);
                rows.truncate(room);
                room -= rows.len();
                out.extend(rows);
            }
            let skip = skip.saturating_sub(above);
            let own = self.anchor.filter(|_| selecting);
            let own = own.map(|(anchor, shape)| (shape, self.taken(anchor, shape)));
            let ends = own.or(other.map(|(_, shape, ends, _)| (shape, ends)));
            let selected = |i: usize, col: usize, cells: usize| {
                ends.is_some_and(|(shape, (start, end))| match shape {
                    Shape::Lines => (start.row..=end.row).contains(&row),
                    Shape::Block => block.is_some_and(|block| {
                        (block.top..=block.bottom).contains(&row)
                            && col + cells > block.left
                            && col <= block.right
                    }),
                    _ => (start..=end).contains(&Pos::new(row, i)),
                })
            };
            let matched = found.get(nth).map_or(&[][..], Vec::as_slice);
            let from = if rows.wrap {
                skip * rows.width
            } else {
                self.left
            };
            let signs = self.sign_width();
            // Text above the screen shows as <<<, from the first column on. Measured: the number
            // of the cursor's line stays in front of it where the others are relative.
            let kept = match relative && numbered && signs == 0 && row == here.row {
                true => row.to_string().len(),
                false => 0,
            };
            let above = if rows.wrap && from > 0 { 3 } else { 0 };
            let aside = match rows.marked(text) {
                0 => above.min(signs + number - kept.min(number)),
                _ => 0,
            };
            let kinds = RefCell::new(self.kinds(row));
            let written = self.editor.terminal_looks(row);
            let differs = self.marked_line(row).filter(|_| hidden.is_none());
            let mistakes = match hidden {
                None => self.mistakes_shown(row),
                Some(_) => Vec::new(),
            };
            let part = differs.and_then(|own| own.part);
            let properties = match hidden {
                None => self.editor.marked_looks(row),
                Some(_) => Vec::new(),
            };
            let marks: Vec<_> = marked
                .iter()
                .filter_map(|(look, rows)| Some((*look, rows.get(nth)?)))
                .filter(|(_, places)| !places.is_empty())
                .collect();
            let within = |places: &Places, i: usize| {
                let mut places = places.iter();
                places.any(|&(from, to)| (from..to).contains(&i))
            };
            let look = |i: usize, col: usize, cells: usize| {
                let mut text = self.editor.colors.span(&mut kinds.borrow_mut().span(i));
                if let Some((_, own)) = written.iter().find(|(end, _)| i < *end) {
                    text = text.under(*own);
                }
                let mut top = Look::NONE;
                for own in &properties {
                    if own.over && (own.from..own.to).contains(&i) {
                        top = top.under(own.look);
                    } else if (own.from..own.to).contains(&i) {
                        text = match own.combine {
                            true => text.under(own.look),
                            false => own.look,
                        };
                    }
                }
                let wrong = mistakes
                    .iter()
                    .find(|wrong| (wrong.from..wrong.to).contains(&i));
                if let Some(wrong) = wrong {
                    text = self.look_of(wrong.kind.part()).under(text);
                }
                let asked = asked.is_some_and(|((asked, from), (_, to), _)| {
                    asked == row && (from..to).contains(&i)
                });
                let mut over = Look::NONE;
                if asked {
                    over = sought;
                } else if let Some(found) =
                    matched.iter().find(|(from, to)| (*from..*to).contains(&i))
                {
                    // Where a search that is typed goes stands out from the others.
                    over = match row == here.row {
                        true if typing && i >= here.col => sought,
                        true if (found.0..found.1).contains(&here.col) => current,
                        _ => search,
                    };
                }
                for (look, places) in &marks {
                    if within(places, i) {
                        over = over.under(*look);
                    }
                }
                let selected = match selected(i, col, cells) {
                    true => visual,
                    false => Look::NONE,
                };
                Layers {
                    text,
                    over,
                    selected,
                    line: part
                        .filter(|(from, to, _)| (*from..*to).contains(&i))
                        .map(|own| own.2),
                    top,
                }
            };
            // Measured: a closed fold does not show cursorline.
            let holds =
                |pos: Pos| hidden.map_or(row, |(_, last)| last) >= pos.row && row <= pos.row;
            let current = lined && row == here.row && hidden.is_none();
            let beside = self.editor.beside(row).filter(|_| hidden.is_none());
            let of = |group: &[u8]| match group {
                b"" => None,
                group => Some(self.editor.colors.named(group)),
            };
            let line_look = beside.as_ref().and_then(|beside| of(&beside.line));
            let behind = Behind {
                line: match entry == Some(row) {
                    true => Some(self.look_of(Part::QuickFixLine)),
                    false => {
                        let own = current && whole && self.anchor.is_none();
                        let own = own.then(|| self.look_of(Part::CursorLine));
                        // Vim's reference manual, sign-priority.
                        let strong = beside.as_ref().is_some_and(|beside| beside.strong);
                        match (line_look, own) {
                            (Some(line), Some(own)) if strong => Some(own.under(line)),
                            (Some(line), Some(own)) => Some(line.under(own)),
                            (line, own) => line.or(own),
                        }
                        .or(differs.map(|own| own.line))
                    }
                },
                columns: match current {
                    // Measured: the column of the cursor shows in the other lines.
                    true => columns
                        .iter()
                        .skip(usize::from(self.editor.flag("cursorcolumn")))
                        .copied()
                        .collect(),
                    false => columns.clone(),
                },
                cursor: cursor_at.filter(|_| row == place.row && hidden.is_none()),
                block: block.is_some(),
                free: free.filter(|_| {
                    block.is_some_and(|block| (block.top..=block.bottom).contains(&row))
                }),
                special,
                nothing,
                concealed: conceal,
            };
            let concealed = match hidden {
                None => self.concealed(row, here, selecting),
                Some(_) => Vec::new(),
            };
            let mut painted = match hidden {
                None => {
                    let above = above - aside;
                    let tail = |end: usize| self.tail(rows, row, end).0;
                    render(
                        rows, list, text, from, room, above, &behind, &concealed, tail, look,
                    )
                }
                Some(lines) => {
                    let whole = selecting && self.selects_fold(lines);
                    let columns = match block.filter(|_| whole) {
                        Some(block) => block.left..block.right.saturating_add(1),
                        None => 0..if whole { usize::MAX } else { 0 },
                    };
                    vec![
                        self.fold_row(rows, row, &behind, |col| match columns.contains(&col) {
                            true => visual,
                            false => Look::NONE,
                        }),
                    ]
                }
            };
            // What is in front of the text: columns for signs and numbers.
            let mut heads = vec![vec![b' '; signs]; painted.len()];
            if number > 0 {
                let w = number - 1;
                let away = match relative {
                    true if holds(here) => 0,
                    true => self.away(row, here.row),
                    false => 1,
                };
                let num = match away {
                    0 if relative && numbered => format!("{row:<w$} "),
                    distance if relative => format!("{distance:>w$} "),
                    _ => format!("{row:>w$} "),
                };
                for (i, head) in heads.iter_mut().enumerate() {
                    match i + if kept > 0 { 0 } else { skip } {
                        0 => head.extend(&num.as_bytes()[num.len() - number..]),
                        _ => head.resize(signs + number, b' '),
                    }
                }
            }
            let in_number = self.signs_for_numbers() && beside.is_some();
            if let (Some(beside), Some(head)) = (&beside, heads.first_mut().filter(|_| skip == 0)) {
                // Measured: the first row has it, and the number goes also where there is no text.
                let text = match beside.text.is_empty() {
                    true => b"  ",
                    false => &beside.text[..],
                };
                if signs == 2 {
                    head.splice(..signs, text.iter().copied());
                } else if in_number && number > 2 {
                    let mut own = vec![b' '; number - 3];
                    own.extend_from_slice(text);
                    own.push(b' ');
                    *head = own;
                }
            }
            if signs + number > 0 {
                let own = self.look_of(match row.cmp(&here.row) {
                    _ if hidden.is_some() => Part::Folded,
                    Ordering::Equal if current && number_too => Part::CursorLineNr,
                    Ordering::Less if relative => Part::LineNrAbove,
                    Ordering::Greater if relative => Part::LineNrBelow,
                    _ => Part::LineNr,
                });
                let numbers = match own == Look::NONE {
                    true => self.look_of(Part::LineNr),
                    false => own,
                };
                let numbers = beside
                    .as_ref()
                    .and_then(|beside| of(&beside.number))
                    .unwrap_or(numbers);
                let column = self.look_of(match current {
                    true => Part::CursorLineSign,
                    false => Part::SignColumn,
                });
                let sign = beside.as_ref().filter(|beside| !beside.text.is_empty());
                let sign = sign.map(|beside| {
                    let own = of(&beside.current).filter(|_| current);
                    own.or_else(|| of(&beside.look)).unwrap_or(column)
                });
                for (i, (line, head)) in painted.iter_mut().zip(&heads).enumerate() {
                    let first = i + skip == 0;
                    // The text of the sign can have more bytes than cells.
                    let (width, look) = match sign.filter(|_| first) {
                        Some(look) => (head.len() - number * usize::from(signs > 0), look),
                        None => (signs, column),
                    };
                    let numbers = match in_number && first {
                        true => look,
                        false => numbers,
                    };
                    let width = if signs > 0 { width } else { 0 };
                    let mut text = dressed(look, &head[..width]);
                    text.extend(dressed(numbers, &head[width..]));
                    line.put_before(text, signs + number);
                }
                if aside > 0 {
                    // Measured: they are over the number.
                    let mut text = dressed(numbers, &heads[0][..kept]);
                    text.extend(dressed(nothing, &b"<<<"[..aside]));
                    let whole = std::mem::take(&mut painted[0].text);
                    let rest = after(&whole, kept + aside);
                    painted[0].text = [text, rest].concat();
                }
            }
            if folds > 0 {
                let look = self.look_of(match current {
                    true => Part::CursorLineFold,
                    false => Part::FoldColumn,
                });
                for line in &mut painted {
                    let text = self.fold_column(row, folds, &fill);
                    line.put_before(dressed(look, text.as_bytes()), folds);
                }
            }
            if let Some(sign) = self.line_sign() {
                for line in &mut painted {
                    line.put_before(dressed(nothing, &[sign]), 1);
                }
            }
            if holds(here) {
                let (down, col) = self.cell(&rows, here);
                cursor = (out.len() + down + 1, col + 1);
            }
            if room > 0 {
                out.extend(painted);
            }
            let last = fill.lastline.encode_utf8(&mut end);
            if cut && truncated {
                let cells = self.width().min(3);
                let last = last.as_bytes().repeat(cells);
                let text = dressed(self.look_of(Part::NonText), &last);
                out.push(Painted { text, cells });
            } else if let Some(last) = out.last_mut().filter(|_| cut) {
                let lastline = fill.lastline.to_string();
                let left = self.width().saturating_sub(3);
                last.text = clip(&last.text, left);
                let short = left.saturating_sub(last.cells);
                last.text.resize(last.text.len() + short, b' ');
                let more = lastline.repeat(self.width() - left);
                last.text.extend(dressed(nothing, more.as_bytes()));
                last.cells = self.width();
            }
            nth += 1;
        }
        (out, cursor)
    }

    /// Whether some of the lines of a closed fold are selected.
    fn selects_fold(&self, (first, last): (usize, usize)) -> bool {
        self.anchor.is_some_and(|(anchor, _)| {
            let (from, to) = (anchor.min(self.pos), anchor.max(self.pos));
            from.row <= last && first <= to.row
        })
    }

    /// How many rows two lines are away from each other, where a closed fold is one.
    fn away(&self, row: usize, other: usize) -> usize {
        match self.editor.has_folds() {
            false => row.abs_diff(other),
            true => {
                let (low, high) = (row.min(other), self.editor.fold_start(row.max(other)));
                self.lines(low, high).count()
            }
        }
    }

    /// Work out what the closed folds on the screen show.
    pub(crate) fn tell_folds(&mut self) {
        self.fold_texts.clear();
        self.editor.update_folds();
        if self.editor.has_folds() {
            for row in self.shown() {
                if self.editor.closed_fold(row).is_some() {
                    let text = self.editor.fold_text(row);
                    self.fold_texts.push((row, text));
                }
            }
        }
    }

    /// The row of a closed fold.
    fn fold_row(
        &self,
        rows: &Rows,
        row: usize,
        behind: &Behind,
        selected: impl Fn(usize) -> Look,
    ) -> Painted {
        let known = self.fold_texts.iter().find(|(first, _)| *first == row);
        let mut text = known.map_or(Vec::new(), |(_, text)| text.clone());
        let fill = self.fill_chars().fold.to_string();
        let blank = rows.width.saturating_sub(PLAIN.width(&text));
        text.extend(fill.repeat(blank).as_bytes());
        let folded = self.look_of(Part::Folded);
        let looks = |_, col, _| Layers {
            text: folded,
            over: Look::NONE,
            selected: selected(col),
            ..Layers::default()
        };
        let plain = Rows::plain(rows.width);
        let mut painted = render(
            &plain,
            None,
            &text,
            0,
            1,
            0,
            behind,
            &[],
            |_| Vec::new(),
            looks,
        );
        painted.pop().unwrap_or_default()
    }

    /// What the columns for the folds show for a row of a line.
    pub(crate) fn fold_column(&self, row: usize, width: usize, fill: &FillChars) -> String {
        let folds = self.editor.folds_at(row);
        // Measured: the last column stays empty when there are more, but for a closed fold.
        let ends = folds.last().is_some_and(|fold| fold.2);
        let room = width.saturating_sub(usize::from(!ends)).max(1);
        let skip = folds.len().saturating_sub(room);
        let mut text = String::new();
        for (at, &(first, _, closed)) in folds.iter().enumerate().skip(skip) {
            text.push(match () {
                () if closed => fill.foldclose,
                () if first == row => fill.foldopen,
                () if skip == 0 => fill.foldsep,
                () if at < 9 => char::from(b'1' + at as u8),
                () => '>',
            });
        }
        let blank = width - folds.len().min(room);
        text.extend(std::iter::repeat_n(' ', blank));
        text
    }

    /// Where the cursor is on the screen, from the row where its line starts.
    pub(crate) fn cell(&self, rows: &Rows, here: Pos) -> (usize, usize) {
        let own = self.with_inside(&self.rows(), here.row);
        let rows = if own.inside.is_empty() { rows } else { &own };
        let col = self.cursor_column(rows, here);
        let number = self.margin();
        let from = match rows.wrap {
            true => col - col % rows.width,
            false => self.left,
        };
        let gone = self.gone_before(rows, here, from, col);
        let skip = if here.row == self.top { self.skip } else { 0 };
        let above = self.texts_above(here.row);
        let skip = skip.saturating_sub(above);
        match rows.wrap {
            true => (
                (col / rows.width).saturating_sub(skip),
                number + col % rows.width - gone,
            ),
            false => (0, number + col.saturating_sub(self.left + gone)),
        }
    }

    /// How many cells of its row are missing before the cursor, as text there is concealed.
    fn gone_before(&self, rows: &Rows, here: Pos, from: usize, col: usize) -> usize {
        if self.editor.closed_fold(here.row).is_some() {
            return 0;
        }
        let concealed = self.concealed(here.row, here, true);
        let (mut gone, mut stood) = (0, None);
        if concealed.is_empty() {
            return 0;
        }
        for (place, unit) in rows.from(self.line(here.row), from) {
            if place.end <= from {
                let own = concealed
                    .iter()
                    .find(|own| (own.from..own.to).contains(&place.at));
                stood = own.map(|own| own.number).filter(|_| rows.wrap);
                continue;
            }
            let tab = unit == Unit::Scalar('\t') && !rows.columns.list;
            if place.start > col || place.start == col && !tab {
                break;
            }
            let own = concealed
                .iter()
                .find(|own| (own.from..own.to).contains(&place.at));
            let Some(own) = own else {
                if tab && col > place.start {
                    gone = 0;
                }
                stood = None;
                continue;
            };
            let mut cells = place.end.min(col) - place.start.max(from);
            if stood != Some(own.number) {
                let sign = own
                    .sign
                    .map_or(0, |sign| bu_lines::width_of(sign).clamp(1, 2));
                cells -= cells.min(sign as usize);
            }
            stood = Some(own.number);
            gone += cells;
        }
        gone
    }

    /// Where the cursor is in its line: at the end of a tab, and at the start of any other
    /// character. With list that is the start of a tab too.
    pub(crate) fn cursor_column(&self, rows: &Rows, here: Pos) -> usize {
        if self.editor.closed_fold(here.row).is_some() {
            return 0;
        }
        let line = self.line(here.row);
        let own = self.rows_of(here.row);
        let rows = if own.inside.is_empty() { rows } else { &own };
        if self.is_free() && self.outside[0].is_some_and(|(p, _)| p == here) {
            return rows.place(line, here.col).start + self.past_place();
        }
        match self.inserting || self.ahead || self.editor.flag("list") {
            true => rows.place(line, here.col).start,
            false => rows.column(line, here.col),
        }
    }

    /// The column where a motion up or down starts.
    pub(crate) fn goal_here(&self, rows: &Rows) -> usize {
        if self.settled_at == Some(self.pos) && self.editor.closed_fold(self.pos.row).is_some() {
            // Measured: once the screen shows the cursor at the start of the fold, it is there.
            return 0;
        }
        let line = self.line(self.pos.row);
        let own = self.rows_of(self.pos.row);
        let rows = if own.inside.is_empty() { rows } else { &own };
        if self.is_free() && self.outside[0].is_some_and(|(p, _)| p == self.pos) {
            return rows.place(line, self.pos.col).start + self.past_place();
        }
        match self.ahead {
            true => rows.place(line, self.pos.col).start,
            false => rows.column(line, self.pos.col),
        }
    }

    /// Rows that show that a line does not fit.
    fn marks(&self, mark: &[u8], count: usize, indent: usize) -> Painted {
        let folds = self.fold_width();
        let count = count.min(self.width() - folds - indent);
        let column = dressed(self.look_of(Part::FoldColumn), &vec![b' '; folds]);
        let marks = dressed(self.look_of(Part::NonText), &mark.repeat(count));
        Painted {
            text: [column, vec![b' '; indent], marks].concat(),
            cells: folds + indent + count,
        }
    }

    /// The rows of the screen, and where its cursor is, from 1.
    pub fn frame(&mut self, rows: usize, cols: usize) -> (Vec<Vec<u8>>, usize, usize) {
        self.editor.refresh_colors();
        let (mut screen, row, col) = self.compose(rows.max(1), cols.max(1));
        let normal = self.look_of(Part::Normal);
        if normal != Look::NONE {
            // What has no look of its own has this one, up to the ends of the rows.
            let mut plain = b"\x1b[m".to_vec();
            normal.turn(&mut plain);
            for line in &mut screen {
                let mut out = plain.clone();
                let mut rest = &line[..];
                while let Some(at) = rest.windows(3).position(|part| part == b"\x1b[m") {
                    out.extend_from_slice(&rest[..at]);
                    out.extend_from_slice(&plain);
                    rest = &rest[at + 3..];
                }
                out.extend_from_slice(rest);
                let cells = PLAIN.width(&bare(line));
                out.resize(out.len() + cols.saturating_sub(cells), b' ');
                out.extend_from_slice(b"\x1b[m");
                *line = out;
            }
        }
        (screen, row, col)
    }

    /// What a command printed, over the text.
    pub(crate) fn paged(&self, pager: &Pager, rows: usize, cols: usize) -> Vec<Vec<u8>> {
        let command = self.editor.last_command();
        let groups = command.starts_with(b"hi");
        let own = command.starts_with(b"com");
        let places = [&b"marks"[..], b"ju", b"changes"];
        let places = places.iter().any(|name| command.starts_with(name));
        let menus = self.editor.lists_menus();
        pager.screen(&self.drawn, rows, cols, |line| {
            let title = TITLES.iter().any(|title| line.starts_with(title));
            let whole = pager.whole.or_else(|| part_of(line));
            if let Some(part) = title.then_some(Part::Title).or(whole) {
                return dressed(self.look_of(part), line);
            }
            if menus {
                let start = line.trim_ascii_start();
                if start.first().is_some_and(u8::is_ascii_digit) {
                    let at = line.len() - start.len();
                    let at = at + start.iter().position(|b| *b == b' ').map_or(0, |at| at + 1);
                    let name = dressed(self.look_of(Part::Directory), &line[at..]);
                    return [&line[..at], &name].concat();
                }
            }
            if let Some(at) = places.then(|| self.own_text(line)).flatten() {
                let text = dressed(self.look_of(Part::Directory), &line[at..]);
                return [&line[..at], &text].concat();
            }
            if own && line.get(4).is_some_and(u8::is_ascii_uppercase) {
                let end = line[4..].iter().position(|&b| b == b' ');
                let (name, rest) = line[4..].split_at(end.unwrap_or(line.len() - 4));
                let name = dressed(self.look_of(Part::Directory), name);
                return [&line[..4], &name, rest].concat();
            }
            let name = line.iter().position(|&b| b == b' ').unwrap_or(line.len());
            let at = name.max(14);
            let listed = line.get(at..).unwrap_or_default().starts_with(b" xxx");
            if !groups || name > 0 && !listed {
                return line.to_vec();
            }
            let (head, words) = line.split_at(line.len().min(at + 4));
            let mut out = head.to_vec();
            if name > 0 {
                out.truncate(at + 1);
                out.extend(dressed(self.editor.colors.named(&line[..name]), b"xxx"));
            }
            let key = self.look_of(Part::Directory);
            for word in words.split_inclusive(|&b| b == b' ') {
                let end = word.iter().position(|&b| b == b'=').map_or(0, |at| at + 1);
                let name = match word {
                    b"links " | b"to " => word.len(),
                    _ => end,
                };
                out.extend(dressed(key, &word[..name]));
                out.extend_from_slice(&word[name..]);
            }
            out
        })
    }

    /// Where a row of a list of places shows text of this buffer, not the name of a file: after
    /// the name of the place, its line, and its column.
    fn own_text(&self, listed: &[u8]) -> Option<usize> {
        let mut rest = listed.strip_prefix(b">").unwrap_or(listed);
        let mut word = || {
            let trimmed = rest.trim_ascii_start();
            let end = trimmed.iter().position(|&b| b == b' ')?;
            let word;
            (word, rest) = trimmed.split_at(end);
            std::str::from_utf8(word).ok()
        };
        let (_, row, _) = (word()?, word()?.parse().ok()?, word()?);
        let text = rest.get(1..)?;
        let line = self.editor.buffer.line(row)?.trim_ascii_start();
        let own = !text.is_empty() && line.starts_with(text);
        own.then_some(listed.len() - text.len())
    }

    /// Give the windows their sizes, and tell the editor which mode this is.
    pub(crate) fn arrange(&mut self) {
        self.fit();
        self.editor.mode = self.mode_name();
    }

    fn compose(&mut self, rows: usize, cols: usize) -> (Vec<Vec<u8>>, usize, usize) {
        if self.screen != (rows, cols) && self.pager.is_none() {
            // Measured: the messages go with the old size.
            self.message.clear();
        }
        self.screen = (rows, cols);
        let below = self.message_rows();
        self.editor.set_message_rows(below);
        self.editor.set_screen(rows);
        self.editor.cols = Some(cols);
        self.editor.settle_entries();
        self.arrange();
        if self.settled_at.is_none() {
            self.settle_folds();
        }
        // While a search is typed, the screen shows where it goes.
        let shown = self.preview();
        if shown.is_some() {
            self.previewed = Some((self.top, self.skip));
        }
        let here = shown.unwrap_or(self.pos);
        let mut drawn = self.draw(here);
        self.draw_popups(&mut drawn.lines, 0..rows - below, true);
        self.draw_matches(&mut drawn);
        self.draw_pulled(&mut drawn);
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
            Some(b':') if rows > 1 && self.editor.flag("wildmenu") => {
                let looks = [Part::StatusLine, Part::WildMenu].map(|part| self.look_of(part));
                self.prompt.names(cols, looks)
            }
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
            if below == 1 {
                self.drawn.resize(rows - 1, Vec::new());
            }
            let mut screen = self.paged(pager, rows, cols);
            let (prompt, part) = match self.editor.picks() && pager.is_at_end() {
                true => ([bu_lines::PICK, &self.picked].concat(), Part::Normal),
                false if pager.is_at_end() => (pager.prompt().to_owned(), Part::Question),
                false => (pager.prompt().to_owned(), Part::MoreMsg),
            };
            screen.push(dressed(
                self.look_of(part),
                &one_row(prompt.as_bytes(), 0, cols),
            ));
            return (screen, rows, prompt.len().min(cols - 1) + 1);
        }
        self.drawn = lines[..rows - below].to_vec();
        if let Some(names) = names {
            lines[rows - below - 1] = names;
        }
        if self.asking == Some(TEXT) {
            // The lines that were typed push the text up.
            let mut screen = std::mem::take(&mut self.drawn);
            for line in &self.gathered.1 {
                screen.extend(wrapped(line, cols));
            }
            let above = (screen.len() + 1).saturating_sub(rows);
            screen.drain(..above);
            screen.resize(rows - 1, Vec::new());
            lines.splice(..rows - 1, screen);
        }
        // Measured: a key that can be the start of a mapping shows at the cursor while it waits.
        let waits = match self.waiting.last() {
            Some(Key::Byte(b @ b' '..=b'~')) if self.inserting && self.asking.is_none() => Some(*b),
            _ => None,
        };
        // A screen that is too small for its windows can have no row for the cursor.
        let at = cursor.0.wrapping_sub(1);
        if let Some((line, b)) = lines.get_mut(at).zip(waits) {
            *line = with(line, cursor.1 - 1, 1, &[b]);
        }
        if let Some(sign) = self.insertion.sign().filter(|_| self.inserting) {
            if let Some(line) = lines.get_mut(at) {
                let sign = with_carets(sign);
                let piece = dressed(self.look_of(Part::SpecialKey), &sign);
                *line = with(line, cursor.1 - 1, PLAIN.width(&sign), &piece);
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
        if let Some(at) = match below {
            1 => self.last_row(&mut lines[rows - 1], &ruler, (rows, cols)),
            _ => self.message_area(&mut lines[rows - below..], &ruler, (rows, cols)),
        } {
            cursor = at;
        }
        self.draw_popups(&mut lines, rows - below..rows, true);
        self.draw_popups(&mut lines, 0..rows, false);
        if !self.editor.popups().is_empty() {
            self.drawn = lines[..rows - below].to_vec();
        }
        self.drawn_below = lines[rows - below..].to_vec();
        (lines, cursor.0, cursor.1)
    }

    /// Fill more than one row for messages: these start in the first of them, and the mode,
    /// the ruler, and the keys of a command are in the last one.
    fn message_area(
        &mut self,
        area: &mut [Vec<u8>],
        ruler: &Option<Ruler>,
        (rows, cols): (usize, usize),
    ) -> Option<(usize, usize)> {
        let (below, first) = (area.len(), rows - area.len() + 1);
        if let Some(typed) = self.typed_line(below, cols) {
            for (at, line) in area.iter_mut().enumerate().take(typed.starts.len()) {
                *line = self.typed_row(&typed, at, cols);
            }
            return Some((first + typed.cursor.0, typed.cursor.1 + 1));
        }
        let message = match self.editor.question().is_some() {
            true => Vec::new(),
            false => std::mem::take(&mut self.message),
        };
        let mut parts = folded(&message, cols);
        parts.truncate(below);
        let mut cursor = None;
        if self.editor.question().is_some() {
            cursor = self.last_row(&mut area[0], &None, (first, cols));
        } else if !message.is_empty() {
            // Which match it is comes on the last row.
            let counted = std::mem::take(&mut self.counted);
            for (line, part) in area.iter_mut().zip(&parts) {
                self.message.clone_from(part);
                self.last_row(line, &None, (rows, cols));
            }
            self.counted = counted;
        }
        // What fills all rows has the ruler after it.
        self.message = match parts.len() < below {
            true => Vec::new(),
            false => parts.pop().unwrap_or_default(),
        };
        if cursor.is_none() {
            self.last_row(&mut area[below - 1], ruler, (rows, cols));
        } else {
            area[below - 1] = self.only_ruler(ruler, cols);
        }
        self.message = message;
        cursor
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
        // Measured: it has 85 of 100 columns, which titlelen says in Vim.
        let columns = self.screen.1 * 85 / 100;
        let own = self.formatted("titlestring", columns, self.pos, &self.ruler(self.pos));
        if let Some(own) = own {
            return Some(bu_lines::without_controls(&own.text));
        }
        let name = self.editor.current_name();
        let mut title = match name {
            b"" => self.editor.called(self.editor.number()).to_vec(),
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
        size: (usize, usize),
    ) -> Option<(usize, usize)> {
        let mut said = 0;
        let cursor = self.fill_last_row(status, &mut said, ruler, size);
        if let Some(looks) = self.echoed_looks().filter(|_| said >= self.message.len()) {
            let rest = status.split_off(said);
            let mut line = Vec::new();
            for (n, &(at, look)) in looks.iter().enumerate() {
                let end = looks.get(n + 1).map_or(said, |next| next.0.min(said));
                line.extend(dressed(look, &status[at.min(end)..end]));
            }
            *status = [line, rest].concat();
            return cursor;
        }
        let part = match () {
            () if self.editor.question().is_some() => Some(Part::Question),
            () if self.message.is_empty() => Some(Part::ModeMsg),
            () => part_of(&self.message),
        };
        if let Some(part) = part.filter(|_| said > 0) {
            let rest = status.split_off(said.min(status.len()));
            // What a completion found comes after its name.
            let end = status.windows(2).position(|w| w == b") ");
            // On a narrow screen it has no name.
            let short = status.starts_with(b"-- ").then_some(1);
            let end = end.or(short);
            let end = end.filter(|_| self.inserting && self.completing().is_some());
            let note = status.split_off(end.map_or(status.len(), |at| at + 2));
            let found = match note.first() {
                Some(b'P') => Part::ErrorMsg,
                Some(b'm') => Part::MoreMsg,
                Some(b'T') => part,
                _ => Part::WarningMsg,
            };
            let parts = [(part, &status[..]), (found, &note)];
            let parts = parts.map(|(part, text)| dressed(self.look_of(part), text));
            *status = [parts.concat(), rest].concat();
        }
        cursor
    }
    /// The place in the command line that a cell of its rows shows.
    pub(crate) fn typed_at(&self, row: usize, col: usize) -> usize {
        let (rows, cols) = self.screen;
        let below = self.message_rows();
        let line = self.prompt.line();
        let Some(typed) = self.typed_line(below, cols) else {
            return line.len();
        };
        let row = (row + below).saturating_sub(rows);
        let Some(start) = typed.starts.get(row) else {
            return line.len();
        };
        let cell = (start + col).saturating_sub(usize::from(self.asking != Some(TEXT)));
        let mut units = line.unit_indices();
        let shown = |at: usize| PLAIN.width(&typed_text(&line[..at])) > cell;
        let at = units.find(|(at, unit)| shown(at + unit.width()));
        at.map_or(line.len(), |(at, _)| at)
    }
    /// The command line with its sign as so many rows of the screen show it. One row shows the
    /// part with the cursor, and more of them the last rows up to the one with it.
    fn typed_line(&self, height: usize, cols: usize) -> Option<TypedLine> {
        // The note about a paste takes the place of the line that it goes into.
        let noted = self.message == crate::PASTING.as_bytes();
        let sign = self.asking.filter(|_| !noted && height > 0 && cols > 0)?;
        let mut text = vec![sign; usize::from(sign != TEXT)];
        text.extend_from_slice(self.prompt.before_cursor());
        let column = PLAIN.width(&typed_text(&text));
        // Ctrl-V and Ctrl-R show that they wait for a key.
        text.extend_from_slice(self.prompt.waiting());
        // And so does a key that can be the start of a mapping.
        if let Some(Key::Byte(b @ b' '..=b'~')) = self.waiting.last() {
            text.push(*b);
        }
        text.extend_from_slice(&self.prompt.line()[self.prompt.before_cursor().len()..]);
        let mut signs = Vec::new();
        for (at, unit) in text.unit_indices().skip(1) {
            if matches!(unit, Unit::Scalar(c) if c.is_ascii_control()) {
                signs.push(PLAIN.width(&typed_text(&text[..at])));
            }
        }
        let text = typed_text(&text);
        let mut starts = match height {
            1 => vec![(column + 1).saturating_sub(cols)],
            _ => row_starts(&text, cols),
        };
        let row = starts
            .iter()
            .rposition(|&start| start <= column)
            .unwrap_or(0);
        starts.drain(..(row + 1).saturating_sub(height));
        let row = row.min(height - 1);
        let cursor = (row, column - starts[row]);
        Some(TypedLine {
            text,
            signs,
            starts,
            cursor,
        })
    }
    /// One of its rows, where the signs of control characters have a look of their own.
    fn typed_row(&self, typed: &TypedLine, row: usize, cols: usize) -> Vec<u8> {
        let (start, text) = (typed.starts[row], &typed.text);
        let (mut out, mut at) = (Vec::new(), start);
        for &sign in &typed.signs {
            let (from, to) = (sign.max(at), (sign + 2).min(start + cols));
            if from < to {
                out.extend(one_row(text, at, from - at));
                let sign = one_row(text, from, to - from);
                out.extend(dressed(self.look_of(Part::SpecialKey), &sign));
                at = to;
            }
        }
        out.extend(one_row(text, at, start + cols - at));
        out
    }
    /// The last row with nothing but the ruler.
    fn only_ruler(&self, ruler: &Option<Ruler>, cols: usize) -> Vec<u8> {
        let Some(ruler) = ruler else {
            return Vec::new();
        };
        let start = ruler.start(cols);
        let gap = (cols - start).saturating_sub(4).min(14);
        let mut row = vec![b' '; start];
        row.extend(self.last_ruler(ruler, gap));
        row
    }
    /// Fill it with text. The message ends after some bytes.
    fn fill_last_row(
        &self,
        status: &mut Vec<u8>,
        said: &mut usize,
        ruler: &Option<Ruler>,
        (rows, cols): (usize, usize),
    ) -> Option<(usize, usize)> {
        let mut pending = self.pending();
        if let Some(typed) = self.typed_line(1, cols) {
            *status = self.typed_row(&typed, 0, cols);
            return Some((rows, typed.cursor.1 + 1));
        }
        let question = self.editor.question().map(|(.., replacement)| {
            let text = [b"replace with ", replacement, b" (y/n/a/q/l/^E/^Y)?"].concat();
            let room = self.message_room(cols).saturating_sub(1);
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
        if self.anchor.is_some() && !self.message.is_empty() && self.is_between_keys() {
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
        // Measured: where the name of the mode is too long, the keys of a command stand over it.
        let over = ruler
            .as_ref()
            .map_or(0, |ruler| ruler.start(cols).saturating_sub(10));
        let over = over > 0 && question.is_none() && self.message.is_empty() && cols >= 36;
        // So does the ruler.
        let room = match over {
            true if pending.is_empty() => room.min(keys),
            true => keys.saturating_sub(10),
            false => room,
        };
        *status = one_row(&with_carets(&msg), 0, room);
        *said = status.len();
        let below = self.message_rows() > 1;
        if !self.counted.is_empty() && question.is_none() && (below || !self.message.is_empty()) {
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
            // Measured: windows that were there from the start leave it where it was.
            let columns = if self.windows.early { 28 } else { 11 };
            if !pending.is_empty() && used + columns < cols {
                status.resize(status.len() + cols - columns - used, b' ');
                status.extend(pending.bytes());
            }
            return cursor;
        };
        let start = ruler.start(cols);
        if used + ruler.space < cols
            || over && used <= start
            || cols < 36 && used < cols.div_ceil(2)
        {
            // The keys of a command that is not complete have 11 columns before that.
            if !pending.is_empty() && used + 10 <= start {
                status.resize(status.len() + start - 10 - used, b' ');
                status.extend(format!("{pending:<10}").bytes());
            } else {
                status.resize(status.len() + start - used, b' ');
            }
            // On a narrow screen the parts of the ruler are closer.
            let gap = (cols - start).saturating_sub(4).min(14);
            status.extend(self.last_ruler(ruler, gap));
            if cols < 36 {
                *status = clip(status, cols - 1);
            }
        }
        cursor
    }

    /// Where the cursor is in the text, and which part of it the screen shows.
    pub(crate) fn ruler(&self, here: Pos) -> Ruler {
        // The byte of the line, and the column if it is another.
        let row = match self.editor.buffer.len() {
            0 => 0,
            _ => here.row,
        };
        let byte = here.col + 1;
        // Measured: a tab counts as wide as it is without list.
        let mut rows = self.rows();
        if rows.columns.list {
            std::rc::Rc::make_mut(&mut rows).columns.list = false;
        }
        let line = self.line(here.row);
        let column = 1 + match self.inserting || self.ahead {
            _ if self.editor.closed_fold(here.row).is_some() => 0,
            _ if self.is_free() && self.outside[0].is_some_and(|(p, _)| p == here) => {
                rows.place(line, here.col).start + self.past_place()
            }
            true => rows.place(line, here.col).start,
            false => rows.column(line, here.col),
        };
        let location = match byte == column {
            _ if self.line(here.row).is_empty() && !self.inserting => format!("{row},0-{column}"),
            true => format!("{row},{byte}"),
            false => format!("{row},{byte}-{column}"),
        };
        let hidden = self
            .editor
            .fillers(self.top)
            .saturating_sub(self.missing_above(self.top));
        // Measured: one of them alone, above the first line, does not count.
        let above = match (self.top, hidden) {
            (1, 1) => 0,
            (top, hidden) => top - 1 + hidden,
        };
        let below = self.end() - self.last_shown();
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
    pub own: Option<status::Shown>,
}

impl Ruler {
    /// The column where it starts in a row of some width.
    pub(crate) fn start(&self, width: usize) -> usize {
        width.saturating_sub(self.space).max(width.div_ceil(2))
    }
    pub(crate) fn show(&self, gap: usize) -> status::Shown {
        let Self {
            location, progress, ..
        } = self;
        if let Some(own) = &self.own {
            return own.clone();
        }
        if location.len() >= gap && gap < 14 {
            // On a narrow screen there is no room for the second part.
            return location.clone().into_bytes().into();
        }
        let text = format!("{location:<gap$.gap$}{progress}");
        text.into_bytes().into()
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
/// Some cells of a row with their looks.
pub(crate) fn cells_from(row: &[u8], from: usize, cells: usize) -> Vec<u8> {
    let (mut out, mut rest, mut used) = (Vec::new(), row, 0);
    let end = from + cells;
    while let Some(unit) = rest.units().next() {
        let sign = match rest.starts_with(b"\x1b[") {
            true => rest.iter().position(|&b| b == b'm').map(|at| at + 1),
            false => None,
        };
        if let Some(length) = sign {
            if used < end {
                out.extend_from_slice(&rest[..length]);
            }
            rest = &rest[length..];
            continue;
        }
        let own = PLAIN.cells(unit, used);
        if used >= from && used + own <= end {
            out.extend_from_slice(&rest[..unit.width()]);
        } else if used < end {
            // A half of a wide character is blank.
            let shown = (used + own).min(end).saturating_sub(used.max(from));
            out.resize(out.len() + shown, b' ');
        }
        (rest, used) = (&rest[unit.width()..], used + own);
    }
    let missing = end.saturating_sub(used.max(from));
    out.extend(b"\x1b[m");
    out.resize(out.len() + missing, b' ');
    out
}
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
