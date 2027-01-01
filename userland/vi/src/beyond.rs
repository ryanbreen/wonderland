//! Texts that are shown and are not a part of the lines, which text properties have: Vim's
//! reference manual, textprop.txt (virtual-text). Those inside a line move what comes after
//! them, and the others stand above it, after it, or below it.
use crate::{
    display::Painted,
    edit::Visual,
    paint::{dressed, Layers},
    rows::Rows,
};
use bu_bytes::ByteSlice;
use bu_lines::{colors::Look, Aligned, Floating};
use std::rc::Rc;

/// Measured: less room than this for the start of a text, and it goes on in the next row.
const LEAST: usize = 4;
/// What stands for the rest of a text that is cut.
const CUT: &str = "…";

/// A text inside a line, before a byte of it.
#[derive(Clone, PartialEq)]
pub(crate) struct Inside {
    pub at: usize,
    pub cells: usize,
    pub text: Vec<u8>,
    pub look: Look,
}

/// A part of what stands after a line that is in one row.
pub(crate) struct Piece {
    /// Whether it starts a row, and whether that one starts as those of a line do.
    pub fresh: Option<bool>,
    pub blank: usize,
    pub text: Vec<u8>,
    pub look: Look,
}

/// As much of a text as some cells have room for, and how many of them it takes.
fn fitting(rows: &Rows, text: &[u8], room: usize) -> (usize, usize) {
    let mut cells = 0;
    for (at, unit) in text.unit_indices() {
        let own = rows.columns.cells(unit, cells);
        if cells + own > room {
            return (at, cells);
        }
        cells += own;
    }
    (text.len(), cells)
}

/// The start of a text that does not fit, with the sign for the rest where lines fold.
fn cut(rows: &Rows, text: &[u8], room: usize) -> Vec<u8> {
    if rows.wrap && room > 0 && rows.columns.width(text) > room {
        let (end, _) = fitting(rows, text, room.saturating_sub(1));
        return [&text[..end], CUT.as_bytes()].concat();
    }
    text[..fitting(rows, text, room).0].to_vec()
}

/// The pieces of the texts after a line that ends in a column, and how many rows they add. The
/// rows after the first start with some cells of their own.
fn pieces(rows: &Rows, all: &[Floating], col: usize, marked: usize) -> (Vec<Piece>, usize) {
    let width = rows.width.max(1);
    let mut room = match (rows.wrap, col % width) {
        (true, 0) if col > 0 => 0,
        (true, col) => width - col,
        _ => width.saturating_sub(col),
    };
    let (mut out, mut more) = (Vec::new(), 0);
    for own in all {
        let wide = rows.columns.width(&own.text);
        let mut blank = own.padding;
        let mut fresh = None;
        match own.side {
            Aligned::Above | Aligned::Inside => continue,
            Aligned::Below => {
                (fresh, room) = (Some(false), width);
                more += 1;
            }
            Aligned::Right => {
                let cuts = !own.wrap && room >= LEAST;
                if !rows.wrap && room == 0 && !out.is_empty() {
                    (fresh, room, blank) = (Some(false), width, width.saturating_sub(wide));
                    more += 1;
                } else if blank + wide <= room || cuts || !rows.wrap {
                    blank = room.saturating_sub(wide);
                } else if wide <= width {
                    (fresh, room, blank) = (Some(false), width, width - wide);
                    more += 1;
                } else {
                    // Measured: the last row of a longer one is at the right.
                    blank = room.saturating_sub(wide % width);
                }
            }
            Aligned::After => {}
        }
        let left = room.saturating_sub(blank);
        if !rows.wrap || blank + wide <= room || !own.wrap && left >= LEAST {
            let text = cut(rows, &own.text, left);
            room = left.saturating_sub(rows.columns.width(&text));
            out.push(Piece {
                fresh,
                blank: blank.min(width),
                text,
                look: own.look,
            });
            continue;
        }
        let mut rest = &own.text[..];
        let start = usize::from(own.side == Aligned::After) * marked;
        let next = width.saturating_sub(start).max(1);
        while !rest.is_empty() || blank > 0 {
            if room == 0 {
                (fresh, room) = (Some(start > 0), next);
                more += 1;
            }
            let before = blank.min(room);
            let (end, cells) = fitting(rows, rest, room - before);
            out.push(Piece {
                fresh: fresh.take(),
                blank: before,
                text: rest[..end].to_vec(),
                look: own.look,
            });
            // A wide character may have no room in a whole row.
            let stuck = end == 0 && before == 0 && room == next;
            if let Some(piece) = out
                .last_mut()
                .filter(|_| before + cells < room && end < rest.len())
            {
                // The half of a wide character that did not fit.
                piece.text.push(b'>');
            }
            rest = if stuck { &[] } else { &rest[end..] };
            blank -= before;
            room -= before + cells;
            if !rest.is_empty() || blank > 0 {
                room = 0;
            }
        }
    }
    (out, more)
}

impl Visual {
    /// The layout of a line, with the texts that are inside it.
    pub(crate) fn rows_of(&self, row: usize) -> Rc<Rows> {
        self.with_inside(&self.rows(), row)
    }
    pub(crate) fn with_inside(&self, rows: &Rc<Rows>, row: usize) -> Rc<Rows> {
        if !self.editor.buffer.has_virtual() {
            return rows.clone();
        }
        let mut all = self.editor.shown_texts(row);
        all.retain(|own| own.side == Aligned::Inside);
        if all.is_empty() {
            return rows.clone();
        }
        let inside = all.into_iter().map(|own| Inside {
            at: own.at,
            cells: rows.columns.width(&own.text),
            text: own.text,
            look: own.look,
        });
        let mut own = Rows::clone(rows);
        own.inside = inside.collect();
        Rc::new(own)
    }

    /// How many of the rows of a line are for texts above it.
    pub(crate) fn texts_above(&self, row: usize) -> usize {
        if !self.editor.buffer.has_virtual() || self.editor.closed_fold(row).is_some() {
            return 0;
        }
        let all = self.editor.buffer.properties(row).iter();
        all.filter(|own| {
            own.side() == Aligned::Above && own.shown.is_some() && !own.kind.gone.get()
        })
        .count()
    }

    /// As many of them as the window shows.
    pub(crate) fn texts_shown(&self, row: usize) -> usize {
        let skip = if row == self.top { self.skip } else { 0 };
        self.texts_above(row).saturating_sub(skip)
    }

    /// What stands after a line whose text ends in a column, and how many rows it adds.
    pub(crate) fn tail(&self, rows: &Rows, row: usize, end: usize) -> (Vec<Piece>, usize) {
        if !self.editor.buffer.has_virtual() {
            return (Vec::new(), 0);
        }
        let mut all = self.editor.shown_texts(row);
        all.retain(|own| !matches!(own.side, Aligned::Above | Aligned::Inside));
        match all.is_empty() {
            true => (Vec::new(), 0),
            false => pieces(rows, &all, end, rows.marked(self.line(row))),
        }
    }

    /// The rows for the texts above a line, without the first ones.
    pub(crate) fn text_rows_above(&self, row: usize, skip: usize) -> Vec<Painted> {
        let mut all = self.editor.shown_texts(row);
        all.retain(|own| own.side == Aligned::Above);
        let rows = self.rows();
        let before = self.before_missing();
        let paint = |own: Floating| {
            let blank = own.padding.min(rows.width);
            let room = rows.width - blank;
            let text = match own.wrap {
                // Measured: such a text ends at the edge too, without a sign.
                true => own.text[..fitting(&rows, &own.text, room).0].to_vec(),
                false => cut(&rows, &own.text, room),
            };
            let cells = self.margin() + blank + rows.columns.width(&text);
            let blanks = vec![b' '; blank];
            let text = [before.clone(), blanks, dressed(own.look, &text)].concat();
            Painted { text, cells }
        };
        all.into_iter().skip(skip).map(paint).collect()
    }
}

/// How such a text looks, whatever the line around it does.
pub(crate) fn layers(look: Look) -> Layers {
    Layers {
        text: look,
        ..Layers::default()
    }
}
