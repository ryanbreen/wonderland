//! How a table gives up width where the terminal is narrower.
//!
//! The steps are those that util-linux 2.41.5 reports for its own tables when
//! `LIBSMARTCOLS_DEBUG` is set.
use crate::Column;

/// What the cells of a column need, from the widths of its rows.
pub(crate) struct Need {
    /// The width of the heading, and that of the widest cell.
    pub heading: usize,
    pub widest: usize,
    pub average: f64,
    pub deviation: f64,
}

impl Need {
    pub fn new(heading: usize, cells: &[usize]) -> Self {
        let count = cells.len() as f64;
        let average = cells.iter().sum::<usize>() as f64 / count.max(1.);
        let squares: f64 = cells.iter().map(|&w| (w as f64 - average).powi(2)).sum();
        Self {
            heading,
            widest: cells.iter().copied().max().unwrap_or(0),
            average,
            deviation: if count > 1. { (squares / (count - 1.)).sqrt() } else { 0. },
        }
    }
    /// The width a column has where there is room.
    pub fn width(&self, column: &Column) -> usize {
        // A column without any cell takes none of its least width.
        let least = if self.widest == 0 { 0 } else { column.least };
        if self.widest < self.heading {
            self.heading
        } else {
            self.widest.max(least)
        }
    }
    /// The width that holds all but the unusually long cells.
    fn usual(&self) -> usize {
        ((self.average + self.deviation) as usize).max(self.heading)
    }
}

fn total(widths: &[usize]) -> usize {
    widths.iter().sum::<usize>() + widths.len().saturating_sub(1)
}

/// Narrow the columns that can give way until the table is `room` wide, or
/// none of them can give more.
pub(crate) fn fit(columns: &[Column], needs: &[Need], widths: &mut [usize], room: usize) {
    let gives = |i: usize| columns[i].cut || columns[i].spill;
    // The column with the most uneven cells comes first.
    let mut order: Vec<usize> = (0..columns.len()).collect();
    order.sort_by(|&a, &b| needs[a].deviation.total_cmp(&needs[b].deviation));
    order.reverse();
    let Some(&uneven) = order.first() else { return };
    // Leave out the unusually long cells: of that column, of those whose cells
    // may run over, and of those that are cut and have no width of their own,
    // but take a tenth of the terminal.
    let first = order.iter().filter(|&&i| i == uneven && gives(i));
    let running = order.iter().filter(|&&i| columns[i].spill);
    let broad: Vec<bool> = widths.iter().map(|&width| width >= room / 10).collect();
    let cut = order.iter().filter(|&&i| columns[i].cut && columns[i].least == 0 && broad[i]);
    for &i in first.chain(running).chain(cut) {
        let over = total(widths).saturating_sub(room);
        widths[i] -= over.min(widths[i].saturating_sub(needs[i].usual()));
    }
    // Then a little from each in turn.
    loop {
        let before = total(widths);
        for &i in order.iter().filter(|&&i| gives(i)) {
            let over = total(widths).saturating_sub(room);
            if over > 0 {
                let step = if i == uneven { over.min(3) } else { 1 };
                widths[i] -= step.min(widths[i].saturating_sub(needs[i].heading));
            }
        }
        if total(widths) <= room || total(widths) == before {
            break;
        }
    }
    let left = room.saturating_sub(total(widths));
    if let Some(&i) = order.iter().find(|&&i| columns[i].spill && widths[i] < needs[i].width(&columns[i])) {
        widths[i] += left.min(needs[i].width(&columns[i]) - widths[i]);
    }
}
