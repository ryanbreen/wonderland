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
    if total(widths) <= room {
        return;
    }
    let spills = |i: usize| columns[i].spill;
    // A cut column without a width of its own takes a tenth of the terminal, and one that
    // is narrower keeps its long cells at first.
    let broad: Vec<bool> = widths.iter().map(|&width| width >= room / 10).collect();
    let cuts = |i: usize| columns[i].cut && columns[i].least == 0 && broad[i];
    let half = |i: usize| needs[i].deviation * 2. >= needs[i].average;
    let some = |i: usize| needs[i].deviation >= 1.;
    // The column with the widest cell comes first.
    let mut order: Vec<usize> = (0..columns.len()).collect();
    order.sort_by_key(|&i| needs[i].widest);
    order.reverse();
    let Some(&widest) = order.first() else { return };
    order.retain(|&i| columns[i].cut || columns[i].spill);
    // Leave out the unusually long cells: of that column, of those whose cells may run
    // over, and of those that are cut. The most uneven ones of each kind come first.
    let first = order.iter().filter(|&&i| i == widest);
    let uneven = order.iter().filter(|&&i| spills(i) && half(i));
    let running = order.iter().filter(|&&i| spills(i) && some(i));
    let uneven_cut = order.iter().filter(|&&i| cuts(i) && half(i));
    let cut = order.iter().filter(|&&i| cuts(i) && some(i));
    for &i in first.chain(uneven).chain(running).chain(uneven_cut).chain(cut) {
        let over = total(widths).saturating_sub(room);
        widths[i] -= over.min(widths[i].saturating_sub(needs[i].usual()));
    }
    // Then a little from each in turn, and from the uneven ones first.
    for all in [false, true] {
        let mut before = usize::MAX;
        while total(widths) > room && total(widths) < before {
            before = total(widths);
            for &i in order.iter().filter(|&&i| all || needs[i].deviation * 2.2 > needs[i].average) {
                if total(widths) > room {
                    let step = if i == widest { 3 } else { 1 };
                    widths[i] -= step.min(widths[i].saturating_sub(needs[i].heading));
                }
            }
        }
    }
    let mut left = room.saturating_sub(total(widths));
    if let Some(&i) = order.iter().find(|&&i| spills(i) && widths[i] < needs[i].width(&columns[i])) {
        let more = left.min(needs[i].width(&columns[i]) - widths[i]);
        widths[i] += more;
        left -= more;
    }
    if let (Some(width), Some(last)) = (widths.last_mut(), columns.last()) {
        if !last.right {
            *width += left;
        }
    }
}
