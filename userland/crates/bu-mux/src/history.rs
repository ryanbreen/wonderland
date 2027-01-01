//! The lines that left the screen of a pane, packed, and lines laid out for another width.
use crate::cell::{self, Colour, Glyph, Look};
use libvt::{Cell, Drawn, Rare, TermEmu};
use std::collections::VecDeque;

/// A line in a few bytes: first `WRAPPED` and `STYLED`. A styled line then has the number of its
/// runs, and for each the number of its characters and its look. The text comes last, in UTF-8.
/// Marks over a character follow it, and a space after a wide character is left out.
#[derive(Clone, Default)]
pub struct Line(Box<[u8]>);

const WRAPPED: u8 = 1;
const STYLED: u8 = 2;

// What a run has besides its attributes.
const FG: u8 = 1;
const BG: u8 = 2;
const LINE: u8 = 4;
const LINK: u8 = 8;
const ATTRS: u8 = 16;

fn put(mut n: u32, out: &mut Vec<u8>) {
    while n > 127 { out.push(n as u8 | 128); n >>= 7; }
    out.push(n as u8);
}

fn take(bytes: &mut &[u8]) -> u32 {
    let (mut n, mut at) = (0, 0);
    while let Some((&byte, rest)) = bytes.split_first() {
        *bytes = rest;
        n |= u32::from(byte & 127) << at;
        if byte < 128 { break; }
        at += 7;
    }
    n
}

fn put_colour(colour: Colour, out: &mut Vec<u8>) {
    match colour {
        Colour::Default => out.push(0),
        Colour::Terminal => out.push(1),
        Colour::Basic(n) => out.extend([2, n]),
        Colour::Indexed(n) => out.extend([3, n]),
        Colour::Rgb(r, g, b) => out.extend([4, r, g, b]),
    }
}

fn take_colour(bytes: &mut &[u8]) -> Colour {
    let mut next = || {
        let (&first, rest) = bytes.split_first().unwrap_or((&0, &[]));
        *bytes = rest;
        first
    };
    match next() {
        1 => Colour::Terminal,
        2 => Colour::Basic(next()),
        3 => Colour::Indexed(next()),
        4 => Colour::Rgb(next(), next(), next()),
        _ => Colour::Default,
    }
}

fn put_look(look: &Look, out: &mut Vec<u8>) {
    let has = |there: bool, bit: u8| if there { bit } else { 0 };
    out.push(has(look.fg != Colour::Default, FG) | has(look.bg != Colour::Default, BG) | has(look.line != Colour::Default, LINE)
        | has(look.link != 0, LINK) | has(look.attrs != 0, ATTRS));
    for colour in [look.fg, look.bg, look.line] {
        if colour != Colour::Default { put_colour(colour, out); }
    }
    if look.link != 0 { put(look.link, out); }
    if look.attrs != 0 { put(look.attrs.into(), out); }
}

fn take_look(bytes: &mut &[u8]) -> Look {
    let Some((&has, rest)) = bytes.split_first() else { return Look::default() };
    *bytes = rest;
    let mut look = Look::default();
    if has & FG != 0 { look.fg = take_colour(bytes); }
    if has & BG != 0 { look.bg = take_colour(bytes); }
    if has & LINE != 0 { look.line = take_colour(bytes); }
    if has & LINK != 0 { look.link = take(bytes); }
    if has & ATTRS != 0 { look.attrs = take(bytes) as u16; }
    look
}

impl Line {
    pub fn new(glyphs: &[Glyph], wrapped: bool) -> Self {
        let mut runs: Vec<(u32, Look)> = Vec::new();
        let mut text = String::with_capacity(glyphs.len());
        for glyph in glyphs.iter().filter(|glyph| glyph.width != 0) {
            glyph.push_to(&mut text);
            match runs.last_mut() {
                Some((count, look)) if *look == glyph.look => *count += 1,
                _ => runs.push((1, glyph.look)),
            }
        }
        let styled = runs.iter().any(|(_, look)| *look != Look::default());
        let mut out = Vec::with_capacity(text.len() + 1);
        out.push(if wrapped { WRAPPED } else { 0 } | if styled { STYLED } else { 0 });
        if styled {
            put(runs.len() as u32, &mut out);
            for (count, look) in &runs {
                put(*count, &mut out);
                put_look(look, &mut out);
            }
        }
        out.extend_from_slice(text.as_bytes());
        Self(out.into())
    }

    /// The line of a row that leaves the screen.
    fn of_cells(vt: &TermEmu, cells: &[Cell], plain: &mut Vec<u8>) -> Self {
        if !cells.iter().all(|cell| cell.ch.is_ascii() & cell.is_plain()) { return Self::new(&text_of(vt, cells), continues(vt, cells)); }
        plain.clear();
        plain.push(0);
        plain.extend(cells.iter().map(|cell| cell.ch as u8));
        Self(plain[..].into())
    }

    pub fn is_wrapped(&self) -> bool { self.0.first().is_some_and(|flags| flags & WRAPPED != 0) }
    pub fn bytes(&self) -> usize { self.0.len() + size_of::<Self>() }
    pub fn text(&self) -> &str { self.parts().1 }

    fn parts(&self) -> (Vec<(u32, Look)>, &str) {
        let Some((&flags, mut rest)) = self.0.split_first() else { return (Vec::new(), "") };
        let mut runs = Vec::new();
        if flags & STYLED != 0 {
            for _ in 0..take(&mut rest) {
                let count = take(&mut rest);
                runs.push((count, take_look(&mut rest)));
            }
        }
        (runs, std::str::from_utf8(rest).unwrap_or_default())
    }

    pub fn glyphs(&self) -> Vec<Glyph> {
        let (runs, text) = self.parts();
        let mut runs = runs.into_iter();
        let mut run = runs.next().unwrap_or((u32::MAX, Look::default()));
        let mut out = Vec::with_capacity(text.len());
        for c in text.chars() {
            if run.0 == 0 && !cell::joins(&out, c) { run = runs.next().unwrap_or((u32::MAX, Look::default())); }
            if cell::push(&mut out, c, run.1) { run.0 = run.0.saturating_sub(1); }
        }
        out
    }
}

pub fn look(vt: &TermEmu, cell: &Cell) -> (Look, [char; libvt::MARKS]) {
    if cell.is_plain() { return (Look::default(), ['\0'; libvt::MARKS]); }
    let mut look = Look { fg: cell.fg_ink().into(), bg: cell.bg_ink().into(), ..Look::default() };
    let mut set = |on: bool, bit: u16| if on { look.attrs |= bit };
    set(cell.bold, cell::BOLD);
    set(cell.faint(), cell::DIM);
    set(cell.italic(), cell::ITALICS);
    set(cell.struck(), cell::STRIKE);
    set(cell.blinks(), cell::BLINK);
    set(cell.inverse, cell::REVERSE);
    let mut marks = ['\0'; libvt::MARKS];
    let mut line = 1;
    if cell.is_rare() {
        let rare = vt.rare(cell);
        set(rare.hidden, cell::HIDDEN);
        set(rare.overline, cell::OVERLINE);
        line = rare.line;
        marks = rare.marks;
        (look.line, look.link) = (rare.line_ink.into(), rare.link);
    }
    if cell.underline {
        look.attrs |= match line { 2 => cell::DOUBLE, 3 => cell::CURLY, 4 => cell::DOTTED, 5 => cell::DASHED, _ => cell::UNDERSCORE };
    }
    (look, marks)
}

/// Whether the text of a row goes on in the next one.
pub fn continues(vt: &TermEmu, cells: &[Cell]) -> bool { cells.last().is_some_and(|cell| cell.is_rare() && vt.rare(cell).continues) }

/// The glyphs of a row up to the last one that was written.
pub fn text_of(vt: &TermEmu, row: &[Cell]) -> Vec<Glyph> {
    let used = libvt::used(row);
    let empty = used.last().is_some_and(|last| !last.is_written());
    glyphs(vt, &used[..used.len() - usize::from(empty)])
}

pub fn glyphs(vt: &TermEmu, cells: &[Cell]) -> Vec<Glyph> {
    let mut out = Vec::with_capacity(cells.len());
    glyphs_into(vt, cells, &mut out);
    out
}

pub fn glyphs_into(vt: &TermEmu, cells: &[Cell], out: &mut Vec<Glyph>) {
    let mut half = false;
    for (at, cell) in cells.iter().enumerate() {
        // Nearly all of them.
        if !half && matches!(cell.ch, ' '..='~') && cell.is_plain() {
            out.push(Glyph::new(cell.ch, Look::default()));
            continue;
        }
        let (look, marks) = look(vt, cell);
        let (ch, marks) = (crate::text::seen(cell.display_char()), if marks[0] == '\0' { marks } else { marks.map(crate::text::seen) });
        let mut width = if half { 0 } else { crate::text::columns(ch).max(1) as u8 };
        // Marks can make a character wide, unless something else came to its other half.
        if !ch.is_ascii() && libvt::is_regional(ch) || marks[0] != '\0' && width == 1 && libvt::widens(&marks) {
            if !half { width = if cells.get(at + 1).is_none_or(|next| next.ch != ' ') { 1 } else { 2 }; }
        }
        out.push(Glyph { ch, marks, width, look });
        half = width == 2;
    }
    // A wide character whose other half is not there.
    if let Some(last) = out.last_mut().filter(|last| last.width == 2) { (last.ch, last.width) = (' ', 1); }
}

#[derive(Default)]
pub struct History {
    pub lines: VecDeque<Line>,
    pub limit: usize,
    /// The oldest line goes when a new one comes, and not many at once.
    pub is_exact: bool,
    /// How many lines were ever put here, for places that move with the text.
    pub total: u64,
    /// When lines came: the number of the first line that came at a time.
    pub times: VecDeque<(u64, i64)>,
    /// Memory for the next rows, and for one line.
    pub spare: libvt::Rows,
    pub buffer: Vec<u8>,
}

impl History {
    /// Take the lines that left the screen since the last time.
    pub fn drain(&mut self, vt: &mut TermEmu) {
        let mut rows = vt.left_rows(std::mem::take(&mut self.spare));
        if rows.is_empty() {
            self.spare = rows;
            return;
        }
        let time = crate::now();
        // Without lines there is nothing that has a time.
        if self.limit == 0 { self.times.clear(); } else if self.times.back().is_none_or(|&(_, last)| last != time) { self.times.push_back((self.total, time)); }
        self.total += rows.len() as u64;
        let skip = rows.len().saturating_sub(self.limit);
        let mut cells = 0;
        for row in rows.iter().skip(skip) {
            cells += row.len();
            self.lines.push_back(Line::of_cells(vt, row, &mut self.buffer));
        }
        // The memory for many rows is not kept for a few.
        self.spare = if skip == 0 && cells <= 1 << 16 { rows.clear(); rows } else { libvt::Rows::default() };
        self.trim();
    }

    /// The number of the first line that is there.
    pub fn first(&self) -> u64 { self.total - self.lines.len() as u64 }

    /// The lines changed, and the first one keeps its number.
    fn count_from(&mut self, first: u64) {
        self.total = first + self.lines.len() as u64;
        while self.times.len() > 1 && self.times.back().is_some_and(|&(number, _)| number >= self.total) { self.times.pop_back(); }
    }

    /// When the history is full, a tenth of it goes at once, unless it is exact.
    fn trim(&mut self) {
        if self.lines.len() > self.limit {
            let over = self.lines.len() - self.limit;
            let gone = if self.is_exact { over } else { over.max(self.limit / 10) };
            self.lines.drain(..gone.min(self.lines.len()));
            let first = self.first();
            while self.times.get(1).is_some_and(|&(number, _)| number <= first) { self.times.pop_front(); }
        }
    }

    /// Make a screen of so many rows: take rows from its top, or bring lines back.
    /// The answer is where row `y` is then, unless it is gone.
    fn fit(&mut self, screen: &mut Rows, y: usize, rows: usize) -> Option<usize> {
        if let Some(up) = screen.len().checked_sub(rows) {
            let gone = screen.drain(..up);
            if self.limit > 0 { self.lines.extend(gone.map(|(row, wrapped)| Line::new(&row, wrapped))); }
            return y.checked_sub(up);
        }
        let back = self.lines.split_off(self.lines.len().saturating_sub(rows - screen.len()));
        screen.splice(0..0, back.iter().map(|line| (line.glyphs(), line.is_wrapped())));
        screen.resize_with(rows, Default::default);
        Some(y + back.len())
    }

    /// The same, but where the history has no more lines, empty rows come at the top.
    fn fit_top(&mut self, screen: &mut Rows, y: usize, rows: usize) -> usize {
        let missing = rows.saturating_sub(screen.len() + self.lines.len());
        let y = self.fit(screen, y, rows).unwrap_or(0);
        screen.rotate_right(missing);
        y + missing
    }

    /// Keep another number of lines.
    pub fn set_limit(&mut self, limit: usize) {
        self.limit = limit;
        self.trim();
    }

    /// Lay the lines out for another width.
    fn reflow(&mut self, cols: usize) {
        if !self.lines.iter().any(|line| line.is_wrapped() || line.0.len() > cols) { return; }
        let mut group = Rows::new();
        let first = self.first();
        let mut times = std::mem::take(&mut self.times).into_iter().peekable();
        for (number, line) in (first..).zip(std::mem::take(&mut self.lines)) {
            while let Some((_, time)) = times.next_if(|&(begin, _)| begin <= number) { self.times.push_back((first + self.lines.len() as u64, time)); }
            let wrapped = line.is_wrapped();
            if group.is_empty() && !wrapped && line.0.len() <= cols {
                self.lines.push_back(line);
                continue;
            }
            group.push((line.glyphs(), wrapped));
            if !wrapped {
                let (laid, _) = reflow(std::mem::take(&mut group), cols, None);
                self.lines.extend(laid.iter().map(|(glyphs, wrapped)| Line::new(glyphs, *wrapped)));
            }
        }
    }

    pub fn clear(&mut self) { self.lines = VecDeque::new(); }
    pub fn bytes(&self) -> usize { self.lines.iter().map(Line::bytes).sum() }
}

/// Fit the main screen and the history of a pane to another size. The text of a wrapped line is laid out anew.
pub fn resize(vt: &mut TermEmu, history: &mut History, cols: usize, rows: usize) {
    let (cols, rows) = (cols.max(1), rows.max(1));
    let (old_cols, old_rows) = vt.size();
    if (cols, rows) == (old_cols, old_rows) { return; }
    history.drain(vt);
    let first = history.first();
    let main = vt.main();
    let (mut x, mut y) = (main.cursor.0 + usize::from(main.is_full), main.cursor.1);
    let mut screen: Rows = main.cells.chunks_exact(old_cols).map(|row| (text_of(vt, row), continues(vt, row))).collect();
    // Rows below the cursor go first, then those at the top, into the history. A higher screen gets them back.
    let below = old_rows.saturating_sub(rows).min(old_rows - 1 - y);
    screen.truncate(old_rows - below);
    y = history.fit(&mut screen, y, rows).unwrap_or(0);
    if cols != old_cols {
        // Wrapped lines of the history that go on in the screen belong to it.
        let ours = history.lines.iter().rposition(|line| !line.is_wrapped()).map_or(0, |at| at + 1);
        let mut lines: Rows = history.lines.drain(ours..).map(|line| (line.glyphs(), true)).collect();
        y += lines.len();
        x = x.min(screen[y - lines.len()].0.len());
        lines.append(&mut screen);
        (screen, (x, y)) = reflow(lines, cols, Some((x, y)));
        history.count_from(first);
        history.reflow(cols);
        match history.fit(&mut screen, y, rows) {
            Some(place) => y = place,
            None => (x, y) = (0, 0),
        }
    }
    history.count_from(first);
    history.trim();
    refit(vt, &screen, (cols, rows), (x, y));
}

/// The same with the last row as what stays where it is: a higher screen shows more at its top, and a lower one loses rows there.
pub fn resize_from_bottom(vt: &mut TermEmu, history: &mut History, cols: usize, rows: usize) {
    let (cols, rows) = (cols.max(1), rows.max(1));
    let (old_cols, old_rows) = vt.size();
    if (cols, rows) == (old_cols, old_rows) { return; }
    history.drain(vt);
    let first = history.first();
    let main = vt.main();
    let (mut x, mut y) = (main.cursor.0 + usize::from(main.is_full), main.cursor.1);
    let mut screen: Rows = main.cells.chunks_exact(old_cols).map(|row| (text_of(vt, row), continues(vt, row))).collect();
    // The row with the cursor stays, and what is below goes instead.
    screen.truncate(old_rows - old_rows.saturating_sub(rows).saturating_sub(y));
    y = history.fit_top(&mut screen, y, rows);
    if cols != old_cols {
        let ours = history.lines.iter().rposition(|line| !line.is_wrapped()).map_or(0, |at| at + 1);
        let mut lines: Rows = history.lines.drain(ours..).map(|line| (line.glyphs(), true)).collect();
        y += lines.len();
        x = x.min(screen[y - lines.len()].0.len());
        lines.append(&mut screen);
        (screen, (x, y)) = reflow(lines, cols, Some((x, y)));
        history.count_from(first);
        history.reflow(cols);
        y = history.fit_top(&mut screen, y, rows);
    }
    history.count_from(first);
    history.trim();
    refit(vt, &screen, (cols, rows), (x, y));
}

/// Give a screen these rows.
fn refit(vt: &mut TermEmu, screen: &[(Vec<Glyph>, bool)], (cols, rows): (usize, usize), cursor: (usize, usize)) {
    let mut cells = Vec::with_capacity(cols * rows);
    for y in 0..rows {
        let (row, wrapped) = screen.get(y).map_or((&[][..], false), |(row, wrapped)| (&row[..], *wrapped));
        for glyph in row.iter().take(cols) { add_cell(vt, glyph, &mut cells); }
        cells.resize((y + 1) * cols, libvt::unwritten());
        if wrapped { vt.continue_last(&mut cells); }
    }
    vt.refit(cols, rows, cells, cursor);
}

/// Take away what is below the cursor, and bring as many lines back from the history.
pub fn drop_below(vt: &mut TermEmu, history: &mut History) {
    let (cols, rows) = vt.size();
    let main = vt.main();
    let (x, y) = (main.cursor.0 + usize::from(main.is_full), main.cursor.1);
    let mut screen: Rows = main.cells.chunks_exact(cols).take(y + 1).map(|row| (text_of(vt, row), continues(vt, row))).collect();
    let count = (rows - screen.len()).min(history.lines.len());
    let first = history.first();
    let back = history.lines.split_off(history.lines.len() - count);
    history.count_from(first);
    screen.splice(0..0, back.iter().map(|line| (line.glyphs(), line.is_wrapped())));
    refit(vt, &screen, (cols, rows), (x, y + count));
}

fn add_cell(vt: &mut TermEmu, glyph: &Glyph, cells: &mut Vec<Cell>) {
    let Glyph { ch, marks, look, .. } = *glyph;
    let has = |bit: u16| look.attrs & bit != 0;
    let line = match look.attrs & cell::LINES { cell::DOUBLE => 2, cell::CURLY => 3, cell::DOTTED => 4, cell::DASHED => 5, _ => 0 };
    vt.add_cell(&Drawn {
        ch,
        fg: look.fg.ink(),
        bg: look.bg.ink(),
        bold: has(cell::BOLD),
        faint: has(cell::DIM),
        italic: has(cell::ITALICS),
        struck: has(cell::STRIKE),
        blinks: has(cell::BLINK),
        inverse: has(cell::REVERSE),
        underline: look.attrs & cell::LINES != 0,
        rare: Rare { marks, line_ink: look.line.ink(), line, overline: has(cell::OVERLINE), hidden: has(cell::HIDDEN), continues: false, link: look.link, ..Rare::default() },
    }, cells);
}

type Rows = Vec<(Vec<Glyph>, bool)>;

/// Lay rows out for another width, and tell where the cursor gets.
fn reflow(rows: Rows, cols: usize, cursor: Option<(usize, usize)>) -> (Rows, (usize, usize)) {
    let mut out: Rows = Vec::new();
    let mut place = cursor.unwrap_or_default();
    let mut from = 0;
    while from < rows.len() {
        let end = rows[from..].iter().position(|(_, wrapped)| !wrapped).map_or(rows.len(), |at| from + at + 1);
        let mut text: Vec<Glyph> = Vec::new();
        let mut at = None;
        for (index, (row, _)) in rows.iter().enumerate().take(end).skip(from) {
            if cursor.is_some_and(|(_, y)| y == index) { at = Some(text.len() + cursor.unwrap_or_default().0); }
            text.extend_from_slice(row);
        }
        let first = out.len();
        let mut starts = vec![0];
        let mut start = 0;
        while text.len() - start > cols {
            // Both halves of a wide character stay in one row.
            let cut = if cols > 1 && text[start + cols].width == 0 { cols - 1 } else { cols };
            out.push((text[start..start + cut].to_vec(), true));
            start += cut;
            starts.push(start);
        }
        out.push((text[start..].to_vec(), end == rows.len() && rows[end - 1].1));
        if let Some(at) = at {
            let row = starts.iter().rposition(|&start| start <= at).unwrap_or(0);
            place = (at - starts[row], first + row);
        }
        from = end;
    }
    (out, place)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_history_without_lines_takes_no_memory() {
        let mut history = History::default();
        let mut vt = TermEmu::new_pane(8, 2);
        for second in 0..100 {
            vt.feed(b"a\r\nb\r\nc\r\n");
            history.drain(&mut vt);
            // The seconds go by.
            for (_, time) in &mut history.times { *time = second; }
        }
        assert!(history.total > 200 && history.lines.is_empty() && history.times.is_empty());
    }
}
