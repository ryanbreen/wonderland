//! Pop-up windows on the screen: where they are, how they look, and what the keys and the mouse
//! do with them. Vim's reference manual, popup.txt.
use crate::{
    complete::covered,
    display::{cells_from, clip, PLAIN},
    edit::Visual,
    motion::Pos,
    mouse::{Act, Button, Event},
    paint::dressed,
    scripted::FIRST_WINDOW,
    typing::encode,
    windows::Window,
};
use bu_lines::{colors::Look, Beside, Closes, Corner, Local, Placed, Popup, Role};
use bu_screen::Key;
use std::{io, ops::Range};

/// The completion menu is between those below this and the others.
const MENU: i64 = 100;
const BUTTON: &str = "X";
const HANDLE: &str = "⇲";

/// Where a pop-up window is: its first cell from 0, how large it is with what is around its
/// text, and what that is.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Laid {
    corner: (usize, usize),
    size: (usize, usize),
    /// The rows and columns around the text, in the order top, right, bottom, and left.
    sides: [usize; 4],
    room: (usize, usize),
    bar: bool,
    first: usize,
    last: usize,
    /// The rows of its text, as far as they are looked at.
    rows: usize,
    /// The lines of its text.
    count: usize,
    shown: bool,
}
impl Laid {
    fn has(&self, (row, col): (usize, usize)) -> bool {
        let within = |from: usize, size: usize, at: usize| (from..from + size).contains(&at);
        self.shown
            && within(self.corner.0, self.size.0, row)
            && within(self.corner.1, self.size.1, col)
    }
}

/// What the button of the mouse holds of a pop-up window.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Held {
    /// The row and the column in it.
    Whole(usize, (usize, usize)),
    /// The corner that makes it larger.
    Edge(usize),
    /// Nothing that moves.
    Still,
}

/// The title as the top row shows it, where a tab has no column to go to.
fn title_of(popup: &Popup) -> Vec<u8> {
    let mut shown = Vec::new();
    for part in bu_lines::without_controls(&popup.title).split_inclusive(|b| b"\t\n".contains(b)) {
        match part.split_last() {
            Some((b'\t', text)) => shown.extend([text, b"^I"].concat()),
            Some((b'\n', text)) => shown.extend([text, b"^@"].concat()),
            _ => shown.extend(part),
        }
    }
    shown
}

impl Visual {
    /// Do something as if a pop-up window were the current one.
    pub(crate) fn in_popup<T>(&mut self, id: usize, act: impl FnOnce(&mut Self) -> T) -> Option<T> {
        match id == self.windows.current {
            true => Some(act(self)),
            false => self.in_other(id, act),
        }
    }
    pub(crate) fn make_popup(&mut self, file: usize) {
        self.windows.made += 1;
        let id = self.windows.made;
        let window = Window::of_popup(file, Local::of_popup());
        self.windows.popups.insert(id, window);
        self.editor.popped = FIRST_WINDOW + id;
        self.tell_files();
    }
    pub(crate) fn fill_popup(&mut self, id: usize, file: usize) {
        let id = id.saturating_sub(FIRST_WINDOW);
        let Some(window) = self.windows.popups.get_mut(&id) else {
            return;
        };
        let old = std::mem::replace(window, Window::of_popup(file, window.options().clone()));
        self.tell_files();
        self.editor.release(old.file(), false);
    }
    pub(crate) fn drop_popup(&mut self, id: usize) {
        let id = id.saturating_sub(FIRST_WINDOW);
        if let Some(window) = self.windows.popups.remove(&id) {
            self.tell_files();
            self.editor.release(window.file(), false);
        }
    }
    /// Those whose tab page is closed go with it, and those beside the text of a window with that.
    fn prune_popups(&mut self) {
        let gone = |popup: &Popup| {
            let page = popup.page.is_some_and(|page| !self.windows.has_page(page));
            let beside = popup.beside.as_ref();
            page || beside.is_some_and(|own| {
                self.windows
                    .page_of(own.window.saturating_sub(FIRST_WINDOW))
                    .is_none()
            })
        };
        let gone: Vec<_> = self
            .editor
            .popups()
            .iter()
            .filter(|own| gone(own))
            .map(|own| own.id)
            .collect();
        for id in gone {
            self.editor.forget_popup(id);
            self.drop_popup(id);
        }
    }

    /// The row and the first and the last column of a property on the screen, from 0.
    fn property_cells(&mut self, beside: &Beside) -> Option<[usize; 3]> {
        let id = beside.window.checked_sub(FIRST_WINDOW)?;
        let place = self.places().into_iter().find(|place| place.id == id)?;
        let above = self.tab_rows();
        self.in_window_of(&place, |vi| {
            let shown = vi.top..vi.bottom().min(vi.end()) + 1;
            let (row, from, to) = vi.editor.property_among(&beside.kind, beside.id, shown)?;
            let first = vi.cells_of(Pos::new(row, from), place.height)?;
            let line = vi.line(row);
            let last = crate::motion::prev(line, to.max(from + 1).min(line.len()));
            let last = vi.cells_of(Pos::new(row, last), place.height)?;
            Some([
                above + place.row + first[0],
                place.col + first[1],
                place.col + last[2],
            ])
        })
    }

    /// Work out where a pop-up window is, and give it that size.
    fn lay_popup(&mut self, popup: &Popup) -> Laid {
        self.with_laid(popup, |_, laid| laid)
    }
    /// The same, and then something with that in the window, as going there takes a while.
    fn with_laid<T: Default>(
        &mut self,
        popup: &Popup,
        act: impl FnOnce(&mut Self, Laid) -> T,
    ) -> T {
        let beside = popup
            .beside
            .as_ref()
            .map(|beside| self.property_cells(beside));
        let id = popup.id - FIRST_WINDOW;
        let screen = match self.screen {
            (0, _) | (_, 0) => (24, 80),
            screen => screen,
        };
        let on = popup.is_on(self.windows.page_id()) && !popup.hidden;
        self.in_popup(id, |vi| {
            if popup.to_end {
                vi.show_end(popup, screen);
            } else if popup.first > 0 {
                vi.top = popup.first.min(vi.end());
            } else if popup.cursorline && vi.pos.row < vi.top {
                vi.top = vi.pos.row;
            }
            (vi.skip, vi.left) = (0, 0);
            let there = beside.flatten();
            let mut laid = vi.lay_text(popup, there, screen);
            if popup.cursorline && popup.first == 0 && vi.pos.row > laid.last {
                vi.top = (vi.pos.row + 1)
                    .saturating_sub(laid.room.0.max(1))
                    .max(vi.top);
                laid = vi.lay_text(popup, there, screen);
                while vi.pos.row > laid.last && vi.top < vi.pos.row {
                    vi.top += 1;
                    laid = vi.lay_text(popup, there, screen);
                }
            }
            let top = vi.top;
            if popup.first == 0 && !popup.to_end {
                vi.follow_preview(popup.role, laid.room.0);
            }
            if vi.top != top {
                laid = vi.lay_text(popup, there, screen);
            }
            (vi.height, vi.cols) = (laid.room.0.max(1), laid.room.1.max(1));
            vi.editor.text_width = Some(vi.rows().width);
            laid.shown = on;
            if beside == Some(None) {
                // Measured: it waits in the corner until its property is there again.
                (laid.shown, laid.corner) = (false, (0, 0));
            }
            act(vi, laid)
        })
        .unwrap_or_default()
    }

    /// Have the last lines of the text in view, as many as there is room for.
    fn show_end(&mut self, popup: &Popup, (h, w): (usize, usize)) {
        let [above, after, below, before] = popup.padding;
        let border = popup.border.map(usize::from);
        let upward = matches!(popup.corner, Corner::BottomLeft | Corner::BottomRight);
        let line = usize::try_from(popup.line).unwrap_or(0);
        let room = if upward && line > 0 { line.min(h) } else { h };
        let room = room.saturating_sub(above + below + border[0] + border[2]);
        let room = if popup.most[0] > 0 {
            room.min(popup.most[0])
        } else {
            room
        };
        self.cols = w
            .saturating_sub(after + before + border[1] + border[3])
            .max(1);
        self.top = self.end();
        let mut rows = self.tall(self.top);
        while self.top > 1 {
            rows += self.tall(self.top - 1);
            if rows > room {
                break;
            }
            self.top -= 1;
        }
    }

    /// The rows and the longest line of the text from its top on, and the last line of them.
    fn text_size(&mut self, most: usize, limit: usize) -> (usize, usize, usize) {
        if let Some((rows, cols)) = self.editor.terminal_size(self.editor.number()) {
            return (rows.min(most), cols.min(limit), self.end());
        }
        self.cols = limit;
        let margin = self.margin();
        let (mut rows, mut longest, mut last) = (0, 0, self.top);
        for row in self.top..=self.end() {
            let line = self.line(row);
            longest = longest.max(margin + self.rows_of(row).place(line, line.len()).start);
            rows += self.tall(row);
            last = row;
            if rows >= most {
                break;
            }
        }
        (rows, longest.min(limit), last)
    }
    fn lay_text(
        &mut self,
        popup: &Popup,
        beside: Option<[usize; 3]>,
        (h, w): (usize, usize),
    ) -> Laid {
        let mut sides = popup.padding;
        for (side, border) in sides.iter_mut().zip(popup.border) {
            *side += usize::from(border);
        }
        if !popup.title.is_empty() && sides[0] == 0 {
            sides[0] = 1;
        }
        let [above, after, below, before] = sides;
        let corner = popup.corner;
        let upward = matches!(corner, Corner::BottomLeft | Corner::BottomRight);
        let right = matches!(corner, Corner::TopRight | Corner::BottomRight);
        let beside = beside.filter(|_| corner != Corner::Center);
        let (mut line, mut col) = (popup.line, popup.col);
        let middle_row = beside.is_none() && line == 0 || corner == Corner::Center;
        let middle_col = beside.is_none() && col == 0 || corner == Corner::Center;
        (line, col) = (line.max(1), col.max(1));
        if let Some([row, from, to]) = beside {
            line = row as i64 + 1 + popup.line + if upward { -1 } else { 1 };
            col = popup.col + if right { from as i64 } else { to as i64 + 2 };
        }
        let line = usize::try_from(line)
            .unwrap_or(0)
            .min(if upward { 2 * h } else { h + 1 });
        let wraps = self.editor.flag("wrap");
        let most = if wraps { w.max(1) } else { usize::MAX };
        let col = usize::try_from(col).unwrap_or(0).clamp(1, most);
        // How many columns there are for the text.
        let free = middle_col || right;
        let mut start = match free {
            true => 0,
            false => (col - 1).min(w.saturating_sub(before + 1)),
        };
        let most = match popup.most[0] {
            0 => h,
            most => most,
        };
        let widest = if popup.most[1] == 0 {
            usize::MAX
        } else {
            popup.most[1]
        };
        let mut room = w.saturating_sub(start + before).max(1);
        let limit = if wraps {
            room.min(widest)
        } else {
            usize::MAX / 4
        };
        let (rows, longest, mut last) = self.text_size(most, limit);
        if !wraps && !popup.fixed && !free && longest.min(widest) > room {
            start = start.min(w.saturating_sub(before + longest.min(widest)));
            room = w.saturating_sub(start + before).max(1);
        }
        let title = match popup.title.is_empty() {
            true => 0,
            false => (PLAIN.width(&title_of(popup)) + 2).saturating_sub(before + after),
        };
        let least = popup.least[1].max(title).min(room);
        let cols = longest.min(widest).min(room).max(least).max(1);
        let mut bar = popup.scrollbar && (self.top > 1 || last < self.end());
        // Measured: a bar that comes only where the rows are cut moves nothing.
        let early = usize::from(bar);
        let mut height = rows.min(most).max(popup.least[0].min(most));
        let around = above + below;
        let first = match () {
            () if middle_row => {
                height = height.min(h.saturating_sub(around).max(1));
                h.saturating_sub(height + around) / 2
            }
            () if upward => match line.checked_sub(height + around) {
                Some(first) => first.min(h.saturating_sub(1)),
                None if popup.inverts && h > 2 * line + 1 => {
                    let room = h.saturating_sub(line + 1 + around).max(1);
                    bar |= popup.scrollbar && height > room;
                    height = height.min(room);
                    line + 1
                }
                None => {
                    height = height.min(line.saturating_sub(around).max(1));
                    0
                }
            },
            () => {
                let first = line.max(1) - 1;
                let whole = height;
                height = height.min(h.saturating_sub(first).max(1));
                let over = first + height + around > h;
                let none = first + around >= h;
                if over && popup.inverts && first > 1 && (none || 2 * first + 1 > h) {
                    height = whole.min((first - 1).saturating_sub(around).max(1));
                    (first - 1).saturating_sub(height + around)
                } else if over {
                    bar |= popup.scrollbar;
                    height = height.min(h.saturating_sub(first + around).max(1));
                    first
                } else {
                    first
                }
            }
        };
        let whole = cols + before + after + usize::from(bar);
        let left = match () {
            () if middle_col => w.saturating_sub(whole) / 2,
            () if right => col
                .saturating_sub(cols + before + after + early)
                .min(w.saturating_sub(1)),
            () if popup.fixed && !wraps => start,
            () => start.min(w.saturating_sub(cols + before + after + early)),
        };
        if height < rows {
            // The line that is in the last row.
            let mut left = height;
            last = self.top;
            while last < self.end() && left > self.tall(last) {
                left -= self.tall(last);
                last += 1;
            }
        }
        Laid {
            corner: (first, left),
            size: (height + around, whole),
            sides,
            room: (height, cols),
            bar,
            first: self.top,
            last,
            rows,
            count: self.end(),
            shown: true,
        }
    }

    /// Tell the editor where the pop-up windows are.
    pub(crate) fn describe_popups(&mut self) {
        self.prune_popups();
        let page = self.windows.page_id();
        for popup in self.editor.popups().to_vec() {
            let laid = self.lay_popup(&popup);
            let number = popup.page.map_or(0, |id| self.windows.page_number(id));
            let core = (laid.corner.0 + laid.sides[0], laid.corner.1 + laid.sides[3]);
            self.editor.placed.push(Placed {
                id: popup.id,
                corner: [laid.corner.0 + 1, laid.corner.1 + 1],
                size: [laid.size.0, laid.size.1 - usize::from(laid.bar)],
                core: [core.0 + 1, core.1 + 1],
                room: [laid.room.0, laid.room.1],
                first: laid.first,
                last: laid.last,
                bar: laid.bar,
                shown: laid.shown && popup.is_on(page),
                page: number,
            });
            let shape = self.in_popup(popup.id - FIRST_WINDOW, |vi| bu_lines::Shape {
                id: popup.id,
                file: vi.editor.number(),
                height: laid.room.0,
                width: laid.room.1,
                top: laid.first,
                bottom: laid.last,
                lines: vi.end(),
                place: (vi.pos.row, vi.pos.col),
                corner: laid.corner,
                margin: vi.margin(),
                folder: vi.editor.folder.clone(),
                ..Default::default()
            });
            self.editor.popup_shapes.extend(shape);
        }
    }

    /// The rows of its text, each as wide as that is, in its window.
    fn popup_text(&mut self, popup: &Popup, laid: &Laid, base: Look) -> Vec<Vec<u8>> {
        let (height, width) = laid.room;
        let chosen = self.editor.colors.named(b"PopupSelected");
        let number = self.editor.number();
        let screen = self.editor.terminal_screen(number, height, width);
        let mut at = None;
        let text = match screen {
            Some(shown) => crate::terminal::painted(shown),
            None => {
                self.editor.update_folds();
                self.tell_folds();
                if popup.cursorline {
                    let from = self.between(self.top, self.pos.row.max(self.top));
                    at = Some(from..from + self.tall(self.pos.row));
                }
                // A line that is cut has no sign for that here.
                self.height = laid.rows.max(1);
                let mut rows = self.text_rows(self.pos, false).0;
                self.height = height.max(1);
                rows.truncate(laid.rows);
                rows
            }
        };
        let mut text = text.into_iter();
        let rows = 0..height;
        rows.map(|row| {
            let own = text.next().unwrap_or_default();
            let over = match &at {
                Some(at) if at.contains(&row) => chosen,
                _ => Look::NONE,
            };
            let blanks = width.saturating_sub(own.cells);
            tinted(&clip(&own.text, width), base, over, blanks)
        })
        .collect()
    }

    /// The rows of a pop-up window with what is around its text, in that window.
    fn popup_rows(&mut self, popup: &Popup, laid: &Laid) -> Vec<Vec<u8>> {
        let color = self.editor.value("wincolor").to_vec();
        let named = |name: &[u8], usual: Look| match name.is_empty() {
            true => usual,
            false => self.editor.colors.named(name),
        };
        let usual = |name: &str| self.editor.colors.named(name.as_bytes());
        let plain = match popup.role {
            Role::Info => "PmenuSel",
            _ => "Pmenu",
        };
        let base = named(&color, usual(plain));
        let looks = [0, 1, 2, 3].map(|side| named(&popup.looks[side], base));
        let bar = named(&popup.bar_look, usual("PmenuSbar"));
        let thumb = named(&popup.thumb_look, usual("PmenuThumb"));
        let text = self.popup_text(popup, laid, base);
        let whole = laid.size.1;
        let [top, right, bottom, left] = popup.border;
        let sign = |at: usize| &popup.signs[at][..];
        let blanks = |cells: usize| vec![b' '; cells];
        let inner = whole - usize::from(left).min(whole);
        let inner = inner - usize::from(right).min(inner);
        let held = Self::thumb(laid);
        let mut out = Vec::with_capacity(laid.size.0);
        for row in 0..laid.size.0 {
            let mut line = Vec::new();
            let edge = match () {
                () if row == 0 && top => Some((0, 4, 5)),
                () if row + 1 == laid.size.0 && bottom => Some((2, 7, 6)),
                () => None,
            };
            if let Some((side, first, last)) = edge {
                let mut cells = sign(side).repeat(inner);
                if left {
                    cells = [sign(first), &cells].concat();
                }
                line.extend(dressed(looks[side], &cells));
                if right {
                    // Measured: the corner at the top looks as the right side does.
                    line.extend(dressed(looks[if side == 0 { 1 } else { 2 }], sign(last)));
                }
            } else {
                if left {
                    line.extend(dressed(looks[3], sign(3)));
                }
                match row
                    .checked_sub(laid.sides[0])
                    .filter(|row| *row < laid.room.0)
                {
                    Some(at) => {
                        let before = laid.sides[3] - usize::from(left);
                        let after = laid.sides[1] - usize::from(right);
                        line.extend(dressed(base, &blanks(before)));
                        line.extend(text.get(at).into_iter().flatten());
                        line.extend(dressed(base, &blanks(after)));
                        if laid.bar {
                            let look = if held.contains(&at) { thumb } else { bar };
                            line.extend(dressed(look, b" "));
                        }
                    }
                    None => line.extend(dressed(base, &blanks(inner))),
                }
                if right {
                    line.extend(dressed(looks[1], sign(1)));
                }
            }
            let look = if top { looks[0] } else { base };
            if row == 0 && !popup.title.is_empty() && whole > 2 {
                let title = clip(&title_of(popup), whole - 2);
                line = covered(&line, 1, PLAIN.width(&title), &dressed(look, &title));
            }
            if row == 0 && popup.closes == Closes::Button {
                line = covered(&line, whole - 1, 1, &dressed(look, BUTTON.as_bytes()));
            }
            if row + 1 == laid.size.0 && popup.resizes && bottom && right {
                line = covered(&line, whole - 1, 1, &dressed(looks[2], HANDLE.as_bytes()));
            }
            out.push(line);
        }
        out
    }
    /// The rows of the bar that stand for the part of the text that shows.
    fn thumb(laid: &Laid) -> Range<usize> {
        let height = laid.room.0;
        let lines = laid.count;
        if !laid.bar || lines <= height {
            return 0..height;
        }
        let size = ((height * height + lines / 2) / lines).max(1);
        let from = (laid.first - 1 + lines / height / 2) * (height - size) / (lines - height);
        let from = if laid.first > 1 && height > 1 {
            from.max(1)
        } else {
            from
        };
        let from = from.min(height - size);
        from..from + size
    }

    /// Draw the pop-up windows over some rows of the screen: those that are below the completion
    /// menu, or the others.
    pub(crate) fn draw_popups(&mut self, lines: &mut [Vec<u8>], rows: Range<usize>, low: bool) {
        if self.editor.popups().is_empty() {
            return;
        }
        self.prune_popups();
        let cols = self.screen.1;
        for id in self.editor.popups_on(self.windows.page_id()) {
            let Some(popup) = self.editor.popup(id).cloned() else {
                continue;
            };
            if popup.hidden || (popup.index < MENU) != low {
                continue;
            }
            let (laid, own) = self.with_laid(&popup, |vi, laid| {
                let own = laid.shown.then(|| vi.popup_rows(&popup, &laid));
                (laid, own.unwrap_or_default())
            });
            if !laid.shown {
                continue;
            }
            let (top, left) = laid.corner;
            let width = laid.size.1.min(cols.saturating_sub(left));
            for (at, piece) in own.into_iter().enumerate() {
                let row = top + at;
                let Some(line) = lines.get_mut(row).filter(|_| rows.contains(&row)) else {
                    continue;
                };
                let old = std::mem::take(line);
                *line = covered(&old, left, width, &clip(&piece, width));
                for part in &popup.mask {
                    let real = |n: i64, size: usize| match n {
                        n if n < 0 => size as i64 + 1 + n,
                        n => n,
                    };
                    let [from, to] = [part[0], part[1]].map(|n| real(n, laid.size.1).max(1));
                    let [first, last] = [part[2], part[3]].map(|n| real(n, laid.size.0));
                    let to = to.min(width as i64);
                    if (first..=last).contains(&(at as i64 + 1)) && from <= to {
                        let (from, cells) = (left + from as usize - 1, (to - from) as usize + 1);
                        *line = covered(line, from, cells, &cells_from(&old, from, cells));
                    }
                }
            }
        }
    }

    /// Whether a pop-up window's filter takes a key, or the mouse did something with one.
    pub(crate) fn popup_key(&mut self, key: &Key, out: &mut dyn io::Write) -> bool {
        if self.editor.popups().is_empty()
            || self.normal && !self.editor.feeding
            || self.pager.is_some()
            || self.editor.question().is_some()
            || self.in_command_key(key)
        {
            return false;
        }
        let mouse = Event::of(key);
        if mouse.is_some() {
            self.watch_pointer(out);
        }
        if self.editor.has_filters().is_some() && !matches!(key, Key::Paste(_)) {
            let mut bytes = Vec::new();
            encode(key, &mut bytes);
            let mut taken = false;
            self.tell_all(
                |editor, out| {
                    taken = editor.filter_key(&bytes, out)?;
                    Ok(())
                },
                out,
            );
            self.take_prompt();
            if taken {
                return true;
            }
        }
        mouse.is_some_and(|event| self.popup_mouse(event.act, out))
    }
    /// The pop-up window at a cell of the screen, if one is there.
    fn popup_at(&mut self, cell: (usize, usize)) -> Option<(Popup, Laid)> {
        let all = self.editor.popups_on(self.windows.page_id());
        all.into_iter().rev().find_map(|id| {
            let popup = self.editor.popup(id).filter(|popup| !popup.hidden)?.clone();
            let laid = self.lay_popup(&popup);
            laid.has(cell).then_some((popup, laid))
        })
    }
    fn popup_mouse(&mut self, act: Act, out: &mut dyn io::Write) -> bool {
        let cell = self.pointer();
        match (act, self.popup_held) {
            (Act::Drag(_), Some(held)) => {
                self.pull_popup(held, cell);
                return true;
            }
            (Act::Release(_), Some(_)) => {
                self.popup_held = None;
                return true;
            }
            (Act::Drag(_) | Act::Release(_), None) => return false,
            _ => self.popup_held = None,
        }
        let Some((popup, laid)) = self.popup_at(cell) else {
            return false;
        };
        let (down, across) = (cell.0 - laid.corner.0, cell.1 - laid.corner.1);
        let last = (laid.size.0 - 1, laid.size.1 - 1);
        let end = laid.count;
        let scroll = |by: isize| {
            let first = laid.first.saturating_add_signed(by).max(1);
            first.min((end + 1).saturating_sub(laid.room.0).max(laid.first))
        };
        match act {
            Act::Wheel { across: false, on } => {
                let by = (laid.room.0 / 2).clamp(1, 3) as isize;
                self.scroll_popup(&popup, scroll(if on { by } else { -by }));
            }
            Act::Press(Button::Left) => {
                self.popup_held = Some(Held::Still);
                let button = popup.closes == Closes::Button && (down, across) == (0, last.1);
                if button || popup.closes == Closes::Click {
                    self.tell_all(|editor, out| editor.close_popup(popup.id, -2, out), out);
                    return true;
                }
                let [top, right, bottom, left] = popup.border;
                let edge = top && down == 0
                    || bottom && down == last.0
                    || left && across == 0
                    || right && across == last.1;
                let bar = laid.bar && across + laid.sides_right(&popup) == last.1;
                let within = down
                    .checked_sub(laid.sides[0])
                    .filter(|row| *row < laid.room.0);
                if popup.resizes && (down, across) == last {
                    self.popup_held = Some(Held::Edge(popup.id));
                } else if popup.drags_all || popup.drags && edge {
                    self.popup_held = Some(Held::Whole(popup.id, (down, across)));
                } else if let Some(row) = within.filter(|_| bar) {
                    let up = row < laid.room.0 / 2;
                    self.scroll_popup(&popup, scroll(if up { -1 } else { 1 }));
                }
            }
            _ => {}
        }
        true
    }
    fn scroll_popup(&mut self, popup: &Popup, first: usize) {
        if let Some(popup) = self.editor.popup_mut(popup.id) {
            (popup.first, popup.to_end) = (first, false);
        }
    }
    fn pull_popup(&mut self, held: Held, (row, col): (usize, usize)) {
        let id = match held {
            Held::Whole(id, _) | Held::Edge(id) => id,
            Held::Still => return,
        };
        let Some(popup) = self.editor.popup(id).cloned() else {
            return;
        };
        let laid = self.lay_popup(&popup);
        let Some(popup) = self.editor.popup_mut(id) else {
            return;
        };
        match held {
            Held::Whole(_, (down, across)) => {
                // Vim's reference manual, popup_create-arguments (drag).
                (popup.corner, popup.beside) = (Corner::TopLeft, None);
                popup.line = row.saturating_sub(down) as i64 + 1;
                popup.col = col.saturating_sub(across) as i64 + 1;
            }
            _ => {
                let [above, after, below, before] = laid.sides;
                let rows = (row + 1)
                    .saturating_sub(laid.corner.0 + above + below)
                    .max(1);
                let cols = (col + 1)
                    .saturating_sub(laid.corner.1 + before + after)
                    .max(1);
                (popup.least, popup.most) = ([rows, cols], [rows, cols]);
            }
        }
    }
    /// The window at the pointer for getmousepos(), if that is a pop-up window.
    pub(crate) fn popup_pointed(&mut self) -> Option<Vec<usize>> {
        let cell = self.pointer();
        let (popup, laid) = self.popup_at(cell)?;
        let (down, across) = (cell.0 - laid.corner.0, cell.1 - laid.corner.1);
        let mut all = vec![
            cell.0 + 1,
            cell.1 + 1,
            popup.id,
            down + 1,
            across + 1,
            0,
            0,
            0,
        ];
        let row = down
            .checked_sub(laid.sides[0])
            .filter(|row| *row < laid.room.0);
        let col = across
            .checked_sub(laid.sides[3])
            .filter(|col| *col < laid.room.1);
        if let Some((row, col)) = row.zip(col) {
            let there = self.in_popup(popup.id - FIRST_WINDOW, |vi| vi.column_at(row, col));
            all.splice(5.., there.unwrap_or_default());
        }
        Some(all)
    }

    /// Close those that are only for the place where the cursor was.
    pub(crate) fn watch_popups(&mut self, out: &mut dyn io::Write) {
        if !self.editor.popups_wait(false) {
            self.popup_place = None;
            return;
        }
        let place = (self.pos.row, self.pos.col);
        // Measured: nothing closes before the cursor moves.
        if self
            .popup_place
            .replace(place)
            .is_none_or(|old| old == place)
        {
            return;
        }
        self.leave_popups(false, place, out);
    }
    fn watch_pointer(&mut self, out: &mut dyn io::Write) {
        if self.editor.popups_wait(true) {
            let (row, col) = self.pointer();
            self.leave_popups(true, (row + 1, col), out);
        }
    }
    fn leave_popups(&mut self, mouse: bool, place: (usize, usize), out: &mut dyn io::Write) {
        for id in self.editor.popups_left(mouse, place) {
            self.tell_all(|editor, out| editor.close_popup(id, -1, out), out);
        }
    }
}

impl Laid {
    /// The columns to the right of the bar.
    fn sides_right(&self, popup: &Popup) -> usize {
        usize::from(popup.border[1])
    }
}

/// A row with the look of its window behind it and another one over it, and with blanks after it.
pub(crate) fn tinted(row: &[u8], base: Look, over: Look, blanks: usize) -> Vec<u8> {
    let mut start = Vec::new();
    for look in [base, over] {
        if look != Look::NONE {
            look.turn(&mut start);
        }
    }
    if start.is_empty() {
        return [row, &vec![b' '; blanks]].concat();
    }
    let mut out = start.clone();
    let mut rest = row;
    while let Some(at) = rest.windows(2).position(|pair| pair == b"\x1b[") {
        out.extend_from_slice(&rest[..at]);
        let end = rest[at..]
            .iter()
            .position(|b| *b == b'm')
            .map_or(rest.len(), |end| at + end + 1);
        let sign = &rest[at..end];
        out.extend_from_slice(sign);
        if sign == b"\x1b[m" {
            out.extend_from_slice(&start);
        } else if over != Look::NONE {
            over.turn(&mut out);
        }
        rest = &rest[end..];
    }
    out.extend_from_slice(rest);
    out.resize(out.len() + blanks, b' ');
    out.extend(b"\x1b[m");
    out
}
