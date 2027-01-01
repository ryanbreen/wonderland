//! What a completion says of the match that is selected, in the preview window or in a pop-up
//! window beside the menu: Vim's reference manual, completeopt.
use crate::edit::Visual;
use bu_lines::{Aside, Corner, Role};
use std::io;

/// The columns that are enough beside the menu on its right.
const ENOUGH: usize = 20;

impl Visual {
    /// What the selected match says, if there is a menu.
    fn info_now(&self) -> Option<Vec<u8>> {
        let c = self.insertion.completion.as_ref()?;
        let one = c.selected.and_then(|at| c.matches.get(at))?;
        let info = one.offer.as_ref().map(|offer| offer.info.clone());
        Some(info.unwrap_or_default())
    }
    /// Show what there is to say of a match when another one is selected.
    pub(crate) fn watch_info(&mut self, out: &mut dyn io::Write) {
        if self.insertion.completion.is_none() && self.watch.info.is_none() {
            return;
        }
        let now = self.listed();
        if self.watch.info == now {
            return;
        }
        self.watch.info.clone_from(&now);
        let above = self.has_choice(b"popup") || self.has_choice(b"popuphidden");
        let info = now.and_then(|_| self.info_now());
        let Some(info) = info.filter(|_| above || self.has_choice(b"preview")) else {
            self.editor.hide_info();
            return;
        };
        if !above {
            if !info.is_empty() {
                let (window, place) = (self.windows.current, self.keep_spot(self.pos));
                let held = self.hold_mode(false);
                self.tell_all(|editor, out| editor.preview_info(&info, out), out);
                self.resume_mode(held, false);
                if self.windows.current == window {
                    // The cursor is after the last character again.
                    self.pos = self.find_spot(place);
                }
            }
            return;
        }
        let Some(aside) = self.beside_menu() else {
            return;
        };
        let hidden = self.has_choice(b"popuphidden");
        self.tell_all(
            |editor, out| editor.pop_info(&info, aside, hidden, out),
            out,
        );
    }
    /// The place beside the menu for a pop-up window.
    fn beside_menu(&mut self) -> Option<Aside> {
        // Where the menu is on the screen is known once it is drawn.
        let (rows, cols) = self.screen;
        if rows == 0 {
            return None;
        }
        let cursor = self.frame(rows, cols).1;
        let (whole, plain) = self.editor.info_frame();
        let visible = self.visible();
        let c = self.insertion.completion.as_ref()?;
        let ([height, width, top, col], bar) = c.place?;
        let border = usize::from(!plain);
        let after = col + width + usize::from(bar);
        let (left, right) = (col.saturating_sub(1), cols.saturating_sub(after));
        let aligned = right >= ENOUGH || right >= left;
        let up = whole && top + 1 < cursor;
        let at = visible.iter().position(|&at| Some(at) == c.selected);
        let line = match (whole, up) {
            (true, true) => top + height - border,
            (true, false) => top + 1 - border,
            _ => top + 1 + at.unwrap_or(0).saturating_sub(c.first) - border,
        };
        Some(Aside {
            line: line.max(1),
            col: if aligned { after + 1 } else { left },
            corner: match (aligned, up) {
                (true, false) => Corner::TopLeft,
                (true, true) => Corner::BottomLeft,
                (false, false) => Corner::TopRight,
                (false, true) => Corner::BottomRight,
            },
            room: if aligned { right } else { left },
        })
    }
    /// Whether a pop-up window for the preview shows its cursor.
    pub(crate) fn follow_preview(&mut self, role: Role, rows: usize) {
        let last = self.top + rows.max(1) - 1;
        if role != Role::Preview || (self.top..=last).contains(&self.pos.row) {
            return;
        }
        let most = (self.end() + 1).saturating_sub(rows).max(1);
        self.top = self
            .pos
            .row
            .saturating_sub(rows.saturating_sub(1) / 2)
            .clamp(1, most);
    }
}
