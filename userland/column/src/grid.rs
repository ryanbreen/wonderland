//! The lines of the input, down or across columns of one width.
use crate::table::width as cells;
use std::io::{self, Write};

pub fn grid(
    out: &mut impl Write,
    lines: &[String],
    width: usize,
    across: bool,
    step: Option<usize>,
) -> io::Result<()> {
    if lines.is_empty() {
        return Ok(());
    }
    let max = lines.iter().map(|s| cells(s)).max().unwrap_or(0);
    // Tab stops need their gap after the last cell of a row too.
    let (stride, room) = match step {
        Some(gap) => (max.saturating_add(gap), width.saturating_add(gap)),
        None => ((max / 8 + 1) * 8, width),
    };
    let cols = (room / stride.max(1)).clamp(1, lines.len());
    let rows = lines.len().div_ceil(cols);
    for row in 0..rows {
        for col in 0..cols {
            let index = if across {
                row * cols + col
            } else {
                col * rows + row
            };
            let Some(s) = lines.get(index) else { break };
            write!(out, "{s}")?;
            if col + 1 < cols && index + (if across { 1 } else { rows }) < lines.len() {
                let pad = stride - cells(s);
                if step.is_some() {
                    bu_io::pad(out, b' ', pad)?
                } else {
                    for _ in 0..pad.div_ceil(8) {
                        write!(out, "\t")?
                    }
                }
            }
        }
        writeln!(out)?
    }
    Ok(())
}
