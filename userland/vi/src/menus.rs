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
    typing::{decode_all, encode},
};
use bu_lines::{colors::Part, menus::Area, Feed, Press};
use bu_screen::Key;
use std::io::Write;

/// What a key or the mouse does in a menu.
enum Step {
    Stays,
    /// It goes away, with the row that was picked.
    Ends(Option<usize>),
    /// It goes away, and the button is for what is there without it.
    Passes(Event),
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
        self.editor.show_popup(mode);
        let pointer = Some(self.pointer());
        if let Some(shown) = &mut self.editor.pulled {
            (shown.at, shown.pointer) = (pointer, pointer);
        }
        Ok(())
    }

    /// A key or the mouse while a menu is shown.
    pub(crate) fn menu_key(&mut self, key: &Key, out: &mut dyn Write) -> Result<()> {
        self.keys.pop();
        match self.step_in_menu(key) {
            Step::Stays => Ok(()),
            Step::Ends(row) => self.shut_menu(row, out),
            Step::Passes(event) => {
                self.shut_menu(None, out)?;
                self.mouse_event(event, out)
            }
        }
    }

    /// The same for the menu of a function, which goes on when that has ended.
    pub(crate) fn press_in_menu(&mut self, press: &Press) {
        let keys = match press {
            Press::Key(bytes) => decode_all(bytes),
            Press::Mouse(bytes) if self.takes_mouse() => Vec::from_iter(self.mouse_key(bytes)),
            Press::Screen(rows, cols) => {
                self.screen = (*rows, *cols);
                return;
            }
            _ => return,
        };
        for key in keys {
            let row = match self.step_in_menu(&key) {
                Step::Stays => continue,
                Step::Ends(row) => row,
                Step::Passes(_) => {
                    let mut keys = Vec::new();
                    encode(&key, &mut keys);
                    let feed = Feed {
                        keys,
                        typed: true,
                        ..Feed::default()
                    };
                    self.editor.keys_to_type.push(feed);
                    None
                }
            };
            self.uncover_menu();
            if let Some(shown) = &mut self.editor.pulled {
                shown.ended = Some(row);
            }
            return;
        }
    }

    fn step_in_menu(&mut self, key: &Key) -> Step {
        let pointer = self.pointer();
        let Some(shown) = &mut self.editor.pulled else {
            return Step::Stays;
        };
        let can = |at: &usize| matches!(shown.rows.get(*at), Some(Some(_)));
        let count = shown.rows.len();
        if let Some(event) = Event::of(key) {
            shown.moved |= shown.pointer.is_some_and(|before| before != pointer);
            let (row, col) = pointer;
            let area = shown.area;
            let inside = (area.left..area.left + area.width).contains(&col);
            let on = row.checked_sub(area.top);
            let on = on.filter(|at| inside && *at < area.height);
            return match event.act {
                Act::Drag(_) => {
                    if let Some(at) = on.filter(can) {
                        shown.picked = Some(at);
                    }
                    Step::Stays
                }
                // Measured: to let go of the button where it was pressed is no choice.
                Act::Release(Button::Right) if !shown.moved => Step::Stays,
                Act::Press(Button::Left) | Act::Release(Button::Right) if on.is_some() => {
                    match on.filter(can) {
                        Some(at) => Step::Ends(Some(at)),
                        None => Step::Stays,
                    }
                }
                Act::Press(Button::Left) => Step::Ends(None),
                Act::Press(Button::Right) => Step::Passes(event),
                // Measured: the wheel goes the other way here.
                Act::Wheel { across: false, on } => {
                    self.step_in_menu(if on { &Key::Up } else { &Key::Down })
                }
                _ => Step::Stays,
            };
        }
        let picked = shown.picked;
        match key {
            Key::Down | Key::Byte(b'j') => {
                let from = picked.map_or(0, |at| at + 1);
                shown.picked = (from..count).find(can).or(picked);
            }
            Key::Up | Key::Byte(b'k') => {
                let to = picked.unwrap_or(0);
                shown.picked = (0..to).rev().find(can).or(picked);
            }
            Key::Enter | Key::Byte(10 | 13) => return Step::Ends(picked),
            Key::Escape | Key::Byte(3 | 27) => return Step::Ends(None),
            _ => {}
        }
        Step::Stays
    }

    /// The menu goes away, and what one of its rows says is done.
    fn shut_menu(&mut self, row: Option<usize>, out: &mut dyn Write) -> Result<()> {
        self.uncover_menu();
        let shown = self.editor.pulled.take().unwrap_or_default();
        let path = shown.path(row);
        self.run_unseen(|editor| editor.leave_menu(path.as_deref(), shown.mode, out))
    }
    /// What a command prints comes under the text alone.
    fn uncover_menu(&mut self) {
        let Some(shown) = &mut self.editor.pulled else {
            return;
        };
        let under = std::mem::take(&mut shown.under);
        let rows = self.drawn.iter_mut().skip(shown.area.top);
        rows.zip(under).for_each(|(row, line)| *row = line);
    }

    /// Draw the menu below the cell that it belongs to, or above it where it has no room. The
    /// screen can have another size each time, and the cell can be in a row below the text.
    pub(crate) fn draw_pulled(&mut self, drawn: &mut Drawn) {
        let (bottom, cols) = (drawn.lines.len(), self.screen.1.max(1));
        let pointer = self.pointer();
        let looks = [Part::Pmenu, Part::PmenuSel].map(|part| self.look_of(part));
        let Some(shown) = self.editor.pulled.as_mut().filter(|_| bottom > 0) else {
            return;
        };
        shown.pointer.get_or_insert(pointer);
        let cursor = (drawn.cursor.0.max(1) - 1, drawn.cursor.1.max(1) - 1);
        let (row, col) = shown.at.unwrap_or(cursor);
        let row = row.min(bottom - 1);
        let names = shown.rows.iter();
        let names = names.map(|row| row.as_ref().map_or(&b""[..], |(name, _)| name));
        let names: Vec<_> = names.take(bottom).collect();
        let widest = shown
            .rows
            .iter()
            .flatten()
            .map(|(name, _)| PLAIN.width(name));
        let widest = widest.max().unwrap_or(0).min(cols);
        let height = names.len();
        let up = row + height + 2 >= bottom && 2 * row > bottom && row > 0;
        let top = if up {
            row.saturating_sub(height)
        } else {
            (row + 1).min(bottom - height)
        };
        let col = col.min(cols - widest);
        let (before, after) = (usize::from(col > 0), usize::from(col + widest < cols));
        let width = before + widest + after;
        let under = drawn.lines[top..top + height].to_vec();
        for (at, name) in names.iter().enumerate() {
            let mut text = vec![b' '; before];
            let name = one_row(name, 0, widest);
            let rest = widest.saturating_sub(PLAIN.width(&name)) + after;
            text.extend(name);
            text.resize(text.len() + rest, b' ');
            let look = looks[usize::from(shown.picked == Some(at))];
            let line = &mut drawn.lines[top + at];
            *line = covered(line, col - before, width, &dressed(look, &text));
        }
        shown.area = Area {
            top,
            left: col - before,
            height,
            width,
        };
        shown.under = under;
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
