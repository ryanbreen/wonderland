//! What a window shows of a terminal.
use super::{Editor, Phase, Row, Run, Runs, Terminal, PALETTE};
use crate::{colors::Look, Result};
use bu_mux::{cell::Glyph, history};
use std::io::Write;

/// Cells of the screen that look the same.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Piece {
    pub text: Vec<u8>,
    pub cells: usize,
    pub look: Look,
}
/// The screen of a program as a window has it, and where its cursor is there, from 0.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shown {
    pub rows: Vec<Vec<Piece>>,
    pub cursor: (usize, usize),
}

/// The glyphs of a row as a line of the text, with what looks the same together.
pub(super) fn row_of_glyphs(glyphs: &[Glyph]) -> Row {
    let (mut text, mut runs) = (String::new(), Vec::<Run>::new());
    for glyph in glyphs {
        glyph.push_to(&mut text);
        let (end, look) = (text.len(), glyph.look);
        match runs.last_mut() {
            Some(last) if last.look == look => last.end = end,
            _ => runs.push(Run { end, look }),
        }
    }
    let plain = runs.iter().all(|run| run.look == Default::default());
    Row {
        text: text.into_bytes().into(),
        runs: (!plain).then(|| runs.into()),
    }
}

impl Terminal {
    /// The first 16 colors.
    pub(super) fn palette(&self) -> &[u32; 16] {
        self.colors.as_ref().unwrap_or(&PALETTE)
    }
}

impl Editor {
    /// The screen of a program for a window with so many rows and columns, if the program has
    /// it now. A window that is too small has the lower left part.
    /// The rows and columns of a program that runs.
    pub fn terminal_size(&self, file: usize) -> Option<(usize, usize)> {
        let terminal = self.terminals.get(&file)?;
        (terminal.phase == Phase::Runs).then(|| terminal.size())
    }
    pub fn terminal_screen(&self, file: usize, rows: usize, cols: usize) -> Option<Shown> {
        let terminal = self.terminals.get(&file)?;
        if terminal.phase != Phase::Runs {
            return None;
        }
        let ground = self.ground_of(file).unwrap_or_default();
        let vt = &terminal.vt;
        let (high, wide) = terminal.size();
        let first = high.saturating_sub(rows);
        let mut shown = Shown::default();
        for y in first..high {
            let mut pieces = Vec::<Piece>::new();
            let mut at = 0;
            for glyph in history::glyphs(vt, vt.row(y)) {
                let width = usize::from(glyph.width);
                if width == 0 {
                    continue;
                }
                if at + width > cols {
                    break;
                }
                at += width;
                let look = self.colors.of_program(&glyph.look, terminal.palette());
                let look = ground.under(look);
                let mut text = String::new();
                glyph.push_to(&mut text);
                match pieces.last_mut() {
                    Some(last) if last.look == look => {
                        last.text.extend(text.bytes());
                        last.cells += width;
                    }
                    _ => pieces.push(Piece {
                        text: text.into_bytes(),
                        cells: width,
                        look,
                    }),
                }
            }
            // Blanks that look like nothing do not have to be written.
            if let Some(last) = pieces.last_mut().filter(|last| last.look.is_blank()) {
                let blanks = last.text.iter().rev().take_while(|b| **b == b' ').count();
                last.text.truncate(last.text.len() - blanks);
                last.cells -= blanks;
            }
            shown.rows.push(pieces);
        }
        let (x, y) = vt.cursor();
        shown.cursor = (
            y.saturating_sub(first),
            x.min(wide - 1).min(cols.max(1) - 1),
        );
        Some(shown)
    }
    /// How the parts of a line of the file that is edited look, each with the byte after it, if
    /// a program in a terminal wrote it.
    pub fn terminal_looks(&self, row: usize) -> Vec<(usize, Look)> {
        let Some(terminal) = self.terminals.get(&self.number) else {
            return Vec::new();
        };
        let ground = self.ground_of(self.number).unwrap_or_default();
        let runs: Option<&Runs> = row.checked_sub(1).and_then(|at| terminal.looks.get(at));
        match runs {
            Some(Some(runs)) => {
                let look = |run: &Run| {
                    let look = self.colors.of_program(&run.look, terminal.palette());
                    (run.end, ground.under(look))
                };
                runs.iter().map(look).collect()
            }
            _ if ground == Look::NONE => Vec::new(),
            _ => vec![(usize::MAX, ground)],
        }
    }
    /// What stands behind the name of a terminal: whether its program runs. Measured.
    pub fn terminal_state(&self, file: usize) -> Option<Vec<u8>> {
        let terminal = self.terminals.get(&file)?;
        Some(match terminal.phase {
            Phase::Runs if !terminal.title.is_empty() => crate::without_controls(&terminal.title),
            Phase::Runs => b"running".to_vec(),
            Phase::Rests => b"Terminal".to_vec(),
            Phase::Over if terminal.rested => b"Terminal-finished".to_vec(),
            Phase::Over => b"finished".to_vec(),
        })
    }

    /// The same, for all windows of the page.
    pub(crate) fn fit_all_terminals(&mut self, out: &mut dyn Write) -> Result<()> {
        if self.has_terminals() {
            let shapes = self.windows_now(out)?;
            let page = shapes
                .iter()
                .find(|shape| shape.current)
                .map(|shape| shape.page);
            let shown = shapes.iter().filter(|shape| Some(shape.page) == page);
            let sizes: Vec<_> = shown.map(|s| (s.file, s.height, s.width)).collect();
            self.fit_terminals(&sizes);
        }
        Ok(())
    }
    /// See to it that each terminal has the size of its windows. `windows` has the file of each
    /// one, with its rows and its columns.
    pub fn fit_terminals(&mut self, windows: &[(usize, usize, usize)]) {
        for file in self.terminals.keys().copied().collect::<Vec<_>>() {
            if !self.runs_in(file) {
                continue;
            }
            let own = windows.iter().filter(|window| window.0 == file);
            let least = |(rows, cols): (usize, usize), window: &(usize, usize, usize)| {
                (rows.min(window.1), cols.min(window.2))
            };
            let (rows, cols) = own.fold((usize::MAX, usize::MAX), least);
            // One that no window shows keeps its size.
            if rows == usize::MAX {
                continue;
            }
            let size = self.size_wanted(file, (rows, cols));
            self.size_terminal(file, size);
        }
    }
    /// The size that a terminal gets in a window: Vim's reference manual, termwinsize.
    pub(super) fn size_wanted(&mut self, file: usize, window: (usize, usize)) -> (usize, usize) {
        if let Some(terminal) = self.terminals.get_mut(&file) {
            if let Some((size, of)) = &mut terminal.fixed {
                if *of.get_or_insert(window) == window {
                    return *size;
                }
                terminal.fixed = None;
            }
        }
        let option = self.terminal_text(file, "termwinsize");
        size_in(&option, window)
    }
    pub(super) fn size_terminal(&mut self, file: usize, size: (usize, usize)) {
        let size = (size.0.clamp(1, super::MOST), size.1.clamp(1, super::MOST));
        let Some(terminal) = self.terminals.get_mut(&file) else {
            return;
        };
        if terminal.size() == size {
            return;
        }
        let rows = terminal.resize(size);
        if let Some(job) = &terminal.job {
            if let Some(channel) = &*job.channel.borrow() {
                channel.state.borrow().resize(size.0, size.1);
            }
        }
        match terminal.phase {
            Phase::Rests => terminal.kept.extend(rows),
            _ => {
                self.unlay(file);
                self.lay_rows(file, 0, rows, false);
            }
        }
    }
}

/// What 'termwinsize' makes of the size of a window.
pub(super) fn size_in(option: &[u8], (rows, cols): (usize, usize)) -> (usize, usize) {
    let parts = std::str::from_utf8(option).ok().and_then(|text| {
        let at = text.find(['x', 'X', '*'])?;
        let number = |text: &str| text.parse::<usize>().unwrap_or(0).min(super::MOST);
        let least = text[at..].starts_with('*');
        Some((number(&text[..at]), number(&text[at + 1..]), least))
    });
    match parts {
        None => (rows, cols),
        Some((r, c, true)) => (rows.max(r), cols.max(c)),
        Some((r, c, false)) => {
            let or = |own: usize, other: usize| if own == 0 { other } else { own };
            (or(r, rows), or(c, cols))
        }
    }
}
