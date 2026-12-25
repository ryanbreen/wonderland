//! Aligned columns. Every row is kept until the last one is known, and each
//! column is as wide as its widest cell. ss(8).
use std::io::{self, Write};

pub const COLUMNS: usize = 10;
#[derive(Clone, Copy)]
pub enum Column {
    Kind,
    State,
    Received,
    Sent,
    Local,
    LocalPort,
    Peer,
    PeerPort,
    Process,
    /// Everything the detail options add. Its cells start with their own
    /// blank, or with a line break.
    More,
}
const HEADINGS: [&str; COLUMNS] = [
    "Netid",
    "State",
    "Recv-Q",
    "Send-Q",
    "Local Address",
    ":Port",
    "Peer Address",
    ":Port",
    "Process",
    "",
];
/// Whether a column is set apart from the one before it by a blank.
const APART: [bool; COLUMNS] = [
    false, true, true, true, true, false, true, false, false, false,
];
const RIGHT: [bool; COLUMNS] = [
    false, false, false, false, true, false, true, false, false, false,
];

pub type Row = [Vec<u8>; COLUMNS];
/// Prints rows as they come. A column grows as wide as its widest cell so
/// far, and the heading goes before the first rows.
pub struct Printer {
    shown: [bool; COLUMNS],
    heading: bool,
    width: [usize; COLUMNS],
}
impl Printer {
    pub fn new(shown: [bool; COLUMNS], heading: bool) -> Self {
        Self {
            shown,
            heading,
            width: [0; COLUMNS],
        }
    }
    pub fn print(&mut self, rows: &[Row], w: &mut dyn Write) -> io::Result<()> {
        let mut heading = HEADINGS.map(|h| h.as_bytes().to_vec());
        if !self.shown[Column::Process as usize] {
            heading[Column::Process as usize].clear()
        }
        let heading = Some(&heading).filter(|_| self.heading);
        self.heading = false;
        let count = rows.len() + usize::from(heading.is_some());
        for (i, row) in heading.into_iter().chain(rows).enumerate() {
            // The very last cell has nothing after it to line up.
            let last = i + 1 == count;
            let cells = self.width.iter_mut().zip(row);
            for (w, cell) in cells.take(COLUMNS - usize::from(last)) {
                *w = cell.len().max(*w)
            }
        }
        for row in heading.into_iter().chain(rows) {
            let mut line = vec![];
            for (i, cell) in row.iter().enumerate().filter(|(i, _)| self.shown[*i]) {
                if APART[i] && !line.is_empty() {
                    line.push(b' ')
                }
                let pad = vec![b' '; self.width[i].saturating_sub(cell.len())];
                if RIGHT[i] {
                    line.extend(&pad);
                    line.extend(cell)
                } else {
                    line.extend(cell);
                    line.extend(&pad)
                }
            }
            line.push(b'\n');
            w.write_all(&line)?
        }
        Ok(())
    }
}
