//! What the screen shows of the file.
use super::editor::Editor;
use std::io;

/// Hexadecimal digits in an offset on this screen, at least eight.
pub(super) fn offset_digits(last: u64) -> usize {
    ((64 - last.leading_zeros()).div_ceil(4) as usize).max(8)
}
/// The bytes in a row, and how many are close together.
#[derive(Clone, Copy)]
pub(super) struct Row {
    pub(super) width: usize,
    pub(super) group: usize,
}
impl Row {
    /// The columns of a row, for offsets of eight digits.
    pub(super) fn columns(self) -> usize {
        self.text(self.width) - 1
    }
    /// Where a byte is in hexadecimal, and where it is as text.
    pub(super) fn cell(self, x: usize) -> usize {
        12 + 3 * x + x / self.group
    }
    pub(super) fn text(self, x: usize) -> usize {
        13 + 3 * self.width + (self.width - 1) / self.group + x
    }
}
pub(super) struct Look {
    pub(super) color: bool,
    /// The region from the mark to the cursor, with both ends.
    pub(super) marked: Option<(u64, u64)>,
}
const BOLD: u8 = 1;
const REVERSE: u8 = 2;
const CURSOR: u8 = 4;
/// Flags, and a color or 0.
type Style = (u8, u8);
/// Change from one style to another.
fn restyle(line: &mut Vec<u8>, now: &mut Style, next: Style) {
    if *now == next {
        return;
    }
    *now = next;
    let (flags, color) = next;
    line.extend(b"\x1b[0");
    if flags & BOLD != 0 {
        line.extend(b";1")
    }
    if flags & CURSOR != 0 {
        line.extend(b";34;43")
    } else if color != 0 {
        line.extend(format!(";{color}").bytes())
    }
    if flags & REVERSE != 0 {
        line.extend(b";7")
    }
    line.push(b'm');
}
fn color(b: u8) -> u8 {
    match b {
        0 => 31,
        1..32 => 32,
        32..127 => 0,
        127.. => 34,
    }
}
pub(super) fn lines(
    ed: &mut Editor,
    start: u64,
    rows: usize,
    row: Row,
    look: &Look,
) -> io::Result<Vec<Vec<u8>>> {
    let width = row.width;
    let bytes = ed.bytes(start, rows * width)?;
    let digits = offset_digits(start + (rows * width) as u64 - 1);
    let selected = |at: u64| look.marked.is_some_and(|(a, b)| (a..=b).contains(&at));
    let mut lines = Vec::with_capacity(rows);
    for n in 0..rows {
        let first = start + (n * width) as u64;
        let mut line = format!("{first:0digits$X}   ").into_bytes();
        let cells = bytes.get(n * width..).unwrap_or_default();
        let cells = &cells[..cells.len().min(width)];
        let mut text = Vec::with_capacity(2 * width);
        let (mut now, mut plain) = ((0, 0), (0, 0));
        for (i, &b) in cells.iter().enumerate() {
            let at = first + i as u64;
            let mut flags = 0;
            if ed.changed(at) {
                flags |= BOLD
            }
            if selected(at) {
                flags |= REVERSE
            }
            // The other half of the row shows where the cursor is too.
            let here = |shown: bool| match (at == ed.pos && shown, look.color) {
                (true, true) => BOLD | CURSOR,
                (true, false) => BOLD,
                _ => 0,
            };
            let tint = if look.color { color(b) } else { 0 };
            let mate = if ed.ascii && look.color {
                here(true)
            } else {
                0
            };
            restyle(&mut line, &mut now, (flags | mate, tint));
            line.extend(format!("{b:02X}").bytes());
            let on = i + 1 < cells.len() && selected(at) && selected(at + 1);
            restyle(&mut line, &mut now, (if on { REVERSE } else { 0 }, 0));
            line.push(b' ');
            if (i + 1) % row.group == 0 && i + 1 < width {
                line.push(b' ')
            }
            restyle(&mut text, &mut plain, (flags | here(!ed.ascii), 0));
            text.push(if (32..127).contains(&b) { b } else { b'.' });
        }
        restyle(&mut text, &mut plain, (0, 0));
        if !cells.is_empty() {
            line.resize(line.len() + row.text(0) - row.cell(cells.len()), b' ');
            if cells.len() == width && width % row.group == 0 {
                line.push(b' ')
            }
        }
        line.extend(text);
        lines.push(line);
    }
    Ok(lines)
}
