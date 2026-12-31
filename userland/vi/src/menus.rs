//! The pop-up menu and the menus in the first row of a window: Vim's reference manual, gui.txt,
//! popup-menu and window-toolbar. How they look and what the keys and the mouse do there is
//! measured.
use crate::{
    complete::covered,
    display::{one_row, Drawn, PLAIN},
    edit::{Result, Visual},
    layout::Place,
    mouse::{Act, Button, Event},
    paint::dressed,
    scripted::FIRST_WINDOW,
};
use bu_lines::colors::Part;
use bu_screen::Key;
use std::io::Write;

/// The menu that is shown: the row that is picked, the cell of the screen that it belongs to if
/// that is not the one of the cursor, and where it was drawn.
#[derive(Clone, Debug, Default)]
pub(crate) struct Pulled {
    picked: Option<usize>,
    at: Option<(usize, usize)>,
    area: Area,
    /// The rows of the screen as they are without it.
    under: Vec<Vec<u8>>,
}

#[derive(Clone, Copy, Debug, Default)]
struct Area {
    top: usize,
    left: usize,
    width: usize,
}

impl Visual {
    /// Show the menu of the right button, where the pointer is.
    pub(crate) fn open_menu(&mut self, out: &mut dyn Write) -> Result<()> {
        self.inform();
        let mode = match self.mode_name() {
            "no" => "o",
            "niI" | "niR" | "niV" => "i",
            name => match name.as_bytes()[0] {
                b'V' | 22 => "v",
                b's' | b'S' | 19 => "s",
                b'R' => "i",
                _ => &name[..1],
            },
        };
        if self.editor.awaits("MenuPopup") {
            self.run_unseen(|editor| editor.fire("MenuPopup", mode.as_bytes(), out))?;
        }
        self.pulled = Pulled {
            at: Some(self.pointer()),
            ..Default::default()
        };
        self.editor.show_popup(mode);
        Ok(())
    }

    /// A key or the mouse while a menu is shown.
    pub(crate) fn menu_key(&mut self, key: &Key, out: &mut dyn Write) -> Result<()> {
        self.keys.pop();
        let Some(shown) = self.editor.pulled.clone() else {
            return Ok(());
        };
        let can = |at: &usize| shown.rows[*at].is_some();
        let count = shown.rows.len();
        if let Some(event) = Event::of(key) {
            let (row, col) = self.pointer();
            let area = self.pulled.area;
            let inside = (area.left..area.left + area.width).contains(&col);
            let on = row.checked_sub(area.top).filter(|at| inside && *at < count);
            return match event.act {
                Act::Drag(_) => {
                    if let Some(at) = on.filter(can) {
                        self.pulled.picked = Some(at);
                    }
                    Ok(())
                }
                Act::Press(Button::Left) | Act::Release(Button::Right) if on.is_some() => {
                    match on.filter(can) {
                        Some(at) => self.shut_menu(Some(at), out),
                        None => Ok(()),
                    }
                }
                Act::Press(Button::Left) => self.shut_menu(None, out),
                Act::Press(Button::Right) => {
                    self.shut_menu(None, out)?;
                    self.mouse_event(event, out)
                }
                // Measured: the wheel goes the other way here.
                Act::Wheel { across: false, on } => {
                    let key = if on { Key::Up } else { Key::Down };
                    self.keys.push(key.clone());
                    self.menu_key(&key, out)
                }
                _ => Ok(()),
            };
        }
        let picked = self.pulled.picked;
        match key {
            Key::Down | Key::Byte(b'j') => {
                let from = picked.map_or(0, |at| at + 1);
                self.pulled.picked = (from..count).find(can).or(picked);
            }
            Key::Up | Key::Byte(b'k') => {
                let to = picked.unwrap_or(0);
                self.pulled.picked = (0..to).rev().find(can).or(picked);
            }
            Key::Enter | Key::Byte(10) => return self.shut_menu(picked, out),
            Key::Escape | Key::Byte(3) => return self.shut_menu(None, out),
            _ => {}
        }
        Ok(())
    }

    /// The menu goes away, and what one of its rows says is done.
    fn shut_menu(&mut self, row: Option<usize>, out: &mut dyn Write) -> Result<()> {
        let pulled = std::mem::take(&mut self.pulled);
        // What a command prints comes under the text alone.
        for (at, line) in pulled.under.into_iter().enumerate() {
            if let Some(row) = self.drawn.get_mut(pulled.area.top + at) {
                *row = line;
            }
        }
        let shown = self.editor.pulled.take().unwrap_or_default();
        let row = row.and_then(|at| shown.rows.into_iter().nth(at).flatten());
        let path = row.map(|(_, path)| path);
        self.run_unseen(|editor| editor.leave_menu(path.as_deref(), shown.mode, out))
    }

    /// Draw the menu below the cell that it belongs to, or above it where it has no room.
    pub(crate) fn draw_pulled(&mut self, drawn: &mut Drawn) {
        let Some(shown) = &self.editor.pulled else {
            return;
        };
        let (bottom, cols) = (drawn.lines.len(), self.screen.1.max(1));
        let cursor = (drawn.cursor.0.max(1) - 1, drawn.cursor.1.max(1) - 1);
        let (row, col) = self.pulled.at.unwrap_or(cursor);
        let names: Vec<_> = shown
            .rows
            .iter()
            .map(|row| row.as_ref().map_or(&b""[..], |(name, _)| name))
            .collect();
        let widest = names.iter().map(|name| PLAIN.width(name)).max();
        let widest = widest.unwrap_or(0);
        let height = names.len().min(bottom);
        let up = row + height + 2 >= bottom && 2 * row > bottom && row > 0;
        let top = if up {
            row.saturating_sub(height)
        } else {
            (row + 1).min(bottom - height)
        };
        let col = col.min(cols.saturating_sub(widest));
        let (before, after) = (usize::from(col > 0), usize::from(col + widest < cols));
        let width = before + widest + after;
        let looks = [Part::Pmenu, Part::PmenuSel].map(|part| self.look_of(part));
        self.pulled.under = drawn.lines[top..top + height].to_vec();
        for (at, name) in names.iter().take(height).enumerate() {
            let mut text = vec![b' '; before];
            text.extend(one_row(name, 0, widest));
            text.resize(
                text.len() + widest.saturating_sub(PLAIN.width(name)) + after,
                b' ',
            );
            let look = looks[usize::from(self.pulled.picked == Some(at))];
            let line = &mut drawn.lines[top + at];
            *line = covered(line, col - before, width, &dressed(look, &text));
        }
        self.pulled.area = Area {
            top,
            left: col - before,
            width,
        };
    }

    /// The first row of a window with the names of its menus.
    pub(crate) fn bar_row(&self, place: &Place) -> Vec<u8> {
        let looks = [Part::ToolbarLine, Part::ToolbarButton].map(|part| self.look_of(part));
        let mut out = Vec::new();
        let mut used = 0;
        let mut add = |text: &[u8], look| {
            let text = one_row(text, 0, place.width - used);
            used += PLAIN.width(&text);
            out.extend(dressed(look, &text));
        };
        let mut gap = &b" "[..];
        for (name, _) in self.editor.bar_of(FIRST_WINDOW + place.id) {
            add(gap, looks[0]);
            add(&[b" ", &name[..], b" "].concat(), looks[1]);
            gap = b"  ";
        }
        add(&vec![b' '; place.width], looks[0]);
        out
    }

    /// The left button was pressed on such a row.
    pub(crate) fn press_bar(
        &mut self,
        place: &Place,
        across: usize,
        out: &mut dyn Write,
    ) -> Result<()> {
        let mut start = 1;
        for (name, path) in self.editor.bar_of(FIRST_WINDOW + place.id) {
            let width = PLAIN.width(&name) + 2;
            if (start..start + width).contains(&across) {
                if place.id != self.windows.current {
                    self.enter_from(place.id, out)?;
                }
                return self.run_unseen(|editor| editor.use_bar(&path, out));
            }
            start += width + 2;
        }
        Ok(())
    }
}
