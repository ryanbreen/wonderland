//! What a client sees: the panes of a window, the lines between them, the status line, and what lies over all that.
use crate::{
    cell::{self, Colour, Glyph, Look},
    format::Context,
    history,
    layout::Names,
    mode::Mode,
    model::{now, Pane, Place, Server, Target},
    panes::cells,
    status,
    terminal::{self, Screen},
};
use std::collections::{BTreeMap, BTreeSet};

/// The part of a window that a client shows.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct View {
    pub bigger: bool,
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
    /// The first row for the window on the terminal.
    pub top: usize,
}

/// What the last frame of a client came from. Most frames change a row or two, and only those are made anew then.
pub struct Seen {
    view: View,
    panes: Vec<SeenPane>,
}

struct SeenPane {
    id: u32,
    x: usize,
    y: usize,
    size: (usize, usize),
    /// What a cell without a look of its own has.
    base: Look,
    colours: BTreeMap<u8, Colour>,
    own: [Option<libvt::Color>; 2],
    reversed: bool,
    rares: (usize, usize),
    cells: Vec<libvt::Cell>,
}

impl SeenPane {
    /// All of a pane but its text is as it was. That holds for a list of rare looks that did not begin anew.
    fn is_of(&self, pane: &Pane) -> bool {
        let is_simple =
            pane.modes.is_empty() && !pane.vt.has_changed_colors() && !pane.vt.has_pictures();
        is_simple
            && (self.x, self.y, self.size) == (pane.x, pane.y, pane.size())
            && self.own == pane.vt.own_colors()
            && self.reversed == pane.vt.reversed()
            && pane.vt.looks_as_with(self.rares)
    }
}

pub const UP: usize = 1;
pub const DOWN: usize = 2;
pub const LEFT: usize = 4;
pub const RIGHT: usize = 8;

/// The signs for a line that goes to these sides.
pub fn joint(kind: &str, sides: usize) -> char {
    let set = match kind {
        "double" => "║═╔╗╚╝╠╣╦╩╬",
        "heavy" => "┃━┏┓┗┛┣┫┳┻╋",
        "simple" => "|-+++++++++",
        _ => "│─┌┐└┘├┤┬┴┼",
    };
    let at = match sides {
        _ if sides & (LEFT | RIGHT) == 0 => 0,
        _ if sides & (UP | DOWN) == 0 => 1,
        _ if sides == DOWN | RIGHT => 2,
        _ if sides == DOWN | LEFT => 3,
        _ if sides == UP | RIGHT => 4,
        _ if sides == UP | LEFT => 5,
        _ if sides == UP | DOWN | RIGHT => 6,
        _ if sides == UP | DOWN | LEFT => 7,
        _ if sides == DOWN | LEFT | RIGHT => 8,
        _ if sides == UP | LEFT | RIGHT => 9,
        _ => 10,
    };
    set.chars().nth(at).unwrap_or(' ')
}

impl Server {
    /// Which part of its window a client shows, and where.
    pub fn view(&self, id: u32) -> Option<View> {
        let client = self.clients.get(&id)?;
        let session = client.session?;
        let rows = self.status_rows_of(client);
        let window = self.windows.get(&self.sessions.get(&session)?.window()?)?;
        let (w, h) = (client.width, client.height.saturating_sub(rows));
        let top = if self.text(
            Place {
                session: Some(session),
                ..Place::default()
            },
            "status-position",
        ) == "top"
        {
            rows
        } else {
            0
        };
        if window.w <= w && window.h <= h {
            return Some(View {
                bigger: false,
                x: 0,
                y: 0,
                w: window.w,
                h: window.h,
                top,
            });
        }
        let (seen_w, seen_h) = (w.min(window.w), h.min(window.h));
        let (most_x, most_y) = (window.w - seen_w, window.h - seen_h);
        let (x, y) = match client.pan {
            Some((x, y)) => (x.min(most_x), y.min(most_y)),
            None => {
                let pane = self.panes.get(&self.current_of(id).pane?)?;
                let (cx, cy) = pane.vt.cursor();
                let follow = |at: usize, seen: usize, most: usize| {
                    if at < seen {
                        0
                    } else if at > most {
                        most
                    } else {
                        at - seen / 2
                    }
                };
                (
                    follow(pane.x + cx, seen_w, most_x),
                    follow(pane.y + cy, seen_h, most_y),
                )
            }
        };
        Some(View {
            bigger: true,
            x,
            y,
            w: seen_w,
            h: seen_h,
            top,
        })
    }

    /// Bring the terminal of a client up to date.
    pub fn draw(&mut self, id: u32) {
        let Some(client) = self.clients.get_mut(&id) else {
            return;
        };
        // All that is not text of a pane is looked at again once a second at least.
        let is_new = std::mem::take(&mut client.dirty) || client.status_time != now();
        client.has_output = false;
        let seen = client.seen.take();
        if !is_new && seen.is_some_and(|seen| self.draw_changes(id, seen).is_some()) {
            return;
        }
        if is_new {
            self.status_lines(id);
        }
        if let Some(client) = self.clients.get_mut(&id) {
            client.dirty = false;
        }
        if let Some(window) = self.current_of(id).window {
            self.refresh_choosers(window);
        }
        for pane in self.panes.values_mut() {
            pane.vt.forget_pictures();
        }
        let spare = self
            .clients
            .get_mut(&id)
            .map(|client| std::mem::take(&mut client.spare))
            .unwrap_or_default();
        let Some(screen) = self.picture(id, spare) else {
            return;
        };
        let seen = self.seen(id, &screen);
        let Some(client) = self.clients.get_mut(&id) else {
            return;
        };
        let mut bytes = terminal::update(&client.terminal, client.screen.as_mut(), &screen, None);
        if std::mem::take(&mut client.is_new) {
            bytes.extend_from_slice(client.terminal.questions());
        }
        client.spare = client
            .screen
            .take()
            .map(|before| before.cells)
            .unwrap_or_default();
        if seen.is_some() {
            client.spare.clone_from(&screen.cells);
        }
        (client.screen, client.seen) = (Some(screen), seen);
        if std::mem::take(&mut client.rings) {
            bytes.push(b'\x07');
        }
        if !bytes.is_empty() {
            client.send(crate::wire::Kind::Output, &bytes);
        }
    }

    /// Keep what a frame came from, if the next one can be made of it: nothing but text of panes is on it.
    fn seen(&self, id: u32, screen: &Screen) -> Option<Seen> {
        let client = self.clients.get(&id)?;
        let target = self.current_of(id);
        let window = self.windows.get(&target.window?)?;
        if client.overlay.is_some()
            || client.prompt.is_some()
            || client.message.is_some()
            || !screen.links.is_empty()
            || screen.cells.is_empty()
        {
            return None;
        }
        let mut shown = Vec::new();
        cells(&window.layout, &mut |pane, _| shown.push(pane));
        let panes = shown.into_iter().map(|pane_id| {
            let pane = self.panes.get(&pane_id).filter(|pane| {
                pane.modes.is_empty() && !pane.vt.has_changed_colors() && !pane.vt.has_pictures()
            })?;
            let (w, h) = pane.size();
            let mut cells = Vec::with_capacity(w * h);
            for y in 0..h {
                cells.extend_from_slice(pane.row(y));
            }
            let base = self.base_of(
                pane,
                &Context {
                    client: Some(id),
                    ..Context::of(Target {
                        pane: Some(pane_id),
                        ..target
                    })
                },
            );
            Some(SeenPane {
                id: pane_id,
                x: pane.x,
                y: pane.y,
                size: (w, h),
                base,
                colours: self.colours_of(pane),
                own: pane.vt.own_colors(),
                reversed: pane.vt.reversed(),
                rares: pane.vt.rare_count(),
                cells,
            })
        });
        Some(Seen {
            view: self.view(id)?,
            panes: panes.collect::<Option<_>>()?,
        })
    }

    /// Draw the rows of panes that have another text than in the last frame, if nothing else can have changed.
    /// Without an answer nothing was drawn. Then, and only then, what was seen is of no use any more.
    fn draw_changes(&mut self, id: u32, mut seen: Seen) -> Option<()> {
        let client = self.clients.get_mut(&id)?;
        if client.overlay.is_some() || client.prompt.is_some() || client.message.is_some() {
            return None;
        }
        let (w, h) = (client.width, client.height);
        let before = client.screen.as_ref().filter(|screen| {
            (screen.w, screen.h) == (w, h) && client.spare.len() == screen.cells.len()
        })?;
        let (title, path) = (before.title.clone(), before.path.clone());
        let mut screen = Screen {
            w,
            h,
            cells: std::mem::take(&mut client.spare),
            pastes: true,
            title,
            path,
            ..Screen::default()
        };
        let view = self.view(id).filter(|view| *view == seen.view)?;
        let mut rows = vec![false; h];
        let target = self.current_of(id);
        for seen in &mut seen.panes {
            let pane = self.panes.get(&seen.id).filter(|pane| seen.is_of(pane))?;
            // A style can ask for anything, also for what the program in the pane did just now.
            let context = Context {
                client: Some(id),
                ..Context::of(Target {
                    pane: Some(seen.id),
                    ..target
                })
            };
            if self.base_of(pane, &context) != seen.base || self.colours_of(pane) != seen.colours {
                return None;
            }
            let (w, h) = seen.size;
            seen.rares = pane.vt.rare_count();
            for y in 0..h {
                let (row, old) = (pane.row(y), &mut seen.cells[y * w..(y + 1) * w]);
                if row == old {
                    continue;
                }
                old.copy_from_slice(row);
                let Some(on_screen) = (pane.y + y).checked_sub(view.y).filter(|&row| row < view.h)
                else {
                    continue;
                };
                let mut glyphs = history::glyphs(&pane.vt, row);
                if glyphs.iter().any(|glyph| glyph.look.link != 0) {
                    return None;
                }
                for glyph in &mut glyphs {
                    recolour(&mut glyph.look, pane, &seen.colours);
                    if seen.reversed {
                        glyph.look.attrs ^= cell::REVERSE;
                    }
                    glyph.look = cell::over(glyph.look, &seen.base);
                }
                put_row(&mut screen, &view, pane.x, w, on_screen, &glyphs);
                rows[on_screen + view.top] = true;
            }
        }
        self.put_cursor(&mut screen, &view, target);
        screen.mouse = self.mouse_wish(id, target);
        let client = self.clients.get_mut(&id)?;
        let mut before = client.screen.take()?;
        let bytes = terminal::update(&client.terminal, Some(&mut before), &screen, Some(&rows));
        // Both are the same again. Rows that moved are all between two that changed.
        if let (Some(first), Some(last)) = (
            rows.iter().position(|row| *row),
            rows.iter().rposition(|row| *row),
        ) {
            before.cells[first * w..(last + 1) * w]
                .copy_from_slice(&screen.cells[first * w..(last + 1) * w]);
        }
        (client.spare, client.screen, client.seen) = (before.cells, Some(screen), Some(seen));
        if !bytes.is_empty() {
            client.send(crate::wire::Kind::Output, &bytes);
        }
        Some(())
    }

    fn picture(&self, id: u32, spare: Vec<Glyph>) -> Option<Screen> {
        let client = self.clients.get(&id)?;
        let _ = client.session?;
        let target = self.current_of(id);
        let place: Place = target.into();
        let context = Context {
            client: Some(id),
            ..Context::of(target)
        };
        // The decoder of keys takes pastes apart, and so they always come in brackets.
        let mut screen = Screen {
            pastes: true,
            ..Screen::within(spare, client.width, client.height)
        };
        if client.width == 0 || client.height == 0 {
            return Some(screen);
        }
        let view = self.view(id)?;
        self.draw_window(&mut screen, &view, &context);
        let rows = self.status_rows_of(client);
        let at = if view.top > 0 {
            0
        } else {
            client.height - rows
        };
        for (row, line) in client.lines.iter().take(rows).enumerate() {
            screen.put(0, at + row, client.width, &line.glyphs);
        }
        self.put_cursor(&mut screen, &view, target);
        let line =
            (self.text(place, "message-line").parse().unwrap_or(0)).min(rows.saturating_sub(1));
        let line = if rows == 0 {
            if self.text(place, "status-position") == "top" {
                0
            } else {
                client.height - 1
            }
        } else {
            at + line
        };
        if let Some(prompt) = &client.prompt {
            screen.put(
                0,
                line,
                client.width,
                &prompt.draw(self, &context, client.width),
            );
            screen.cursor = None;
        } else if let Some(message) = &client.message {
            let base = self.look(&context, "message-style");
            screen.put(
                0,
                line,
                client.width,
                &status::lay_out(&message.text, &base, client.width).glyphs,
            );
            screen.cursor = None;
        }
        if let Some(overlay) = &client.overlay {
            overlay.draw(self, &context, &view, &mut screen);
        }
        if self.flag(place, "set-titles") {
            screen.title = Some(self.expand_time(&context, self.text(place, "set-titles-string")));
            screen.path = target
                .pane
                .and_then(|pane| self.panes.get(&pane))
                .map(|pane| pane.reported_path.clone())
                .filter(|path| !path.is_empty());
        }
        screen.mouse = self.mouse_wish(id, target);
        Some(screen)
    }

    /// The cursor of the active pane: where it is, and how it looks.
    fn put_cursor(&self, screen: &mut Screen, view: &View, target: Target) {
        let Some(pane) = target.pane.and_then(|pane| self.panes.get(&pane)) else {
            return;
        };
        let (w, _) = pane.size();
        let cursor = match pane.mode() {
            Some(mode) => mode.cursor(self, pane),
            None if pane.vt.cursor_visible() && !pane.is_dead()
                || pane.empty && pane.vt.cursor_visible() =>
            {
                let (x, y) = pane.vt.cursor();
                Some((x.min(w - 1) + usize::from(pane.vt.row_is_full()), y))
            }
            None => None,
        };
        let on_screen = |(x, y): (usize, usize)| {
            let (x, y) = (
                (pane.x + x).checked_sub(view.x)?,
                (pane.y + y).checked_sub(view.y)?,
            );
            let x = if x == view.w && x == pane.x + w - view.x {
                x - 1
            } else {
                x
            };
            (x < view.w && y < view.h).then_some((x, y + view.top))
        };
        screen.cursor = cursor.and_then(on_screen);
        if pane.modes.is_empty() {
            let own = pane.vt.cursor_shape();
            screen.shape = if own != 0 {
                own
            } else {
                shape(self.text(target.into(), "cursor-style"))
            };
            let option =
                Colour::parse(self.text(target.into(), "cursor-colour")).and_then(Colour::value);
            screen.cursor_colour = pane
                .vt
                .cursor_color()
                .map(|color| Colour::Rgb(color.r, color.g, color.b))
                .and_then(Colour::value)
                .or(option);
        }
    }

    /// What the terminal is to tell of its mouse.
    fn mouse_wish(&self, id: u32, target: Target) -> u16 {
        let on = self.flag(target.into(), "mouse");
        let own = target
            .pane
            .and_then(|pane| self.panes.get(&pane))
            .map_or(0, |pane| pane.vt.mouse_mode());
        let overlay = self
            .clients
            .get(&id)
            .and_then(|client| client.overlay.as_ref())
            .map_or(0, |overlay| overlay.mouse(on));
        if overlay != 0 {
            return overlay;
        }
        if !on {
            return own;
        }
        let window = target.window.and_then(|window| self.windows.get(&window));
        let all = window
            .into_iter()
            .flat_map(|window| &window.panes)
            .filter_map(|pane| self.panes.get(pane))
            .map(|pane| pane.vt.mouse_mode());
        all.max().unwrap_or(0).max(1002)
    }

    fn draw_window(&self, screen: &mut Screen, view: &View, context: &Context) {
        let Some(window) = context.target.window.and_then(|id| self.windows.get(&id)) else {
            return;
        };
        let place: Place = context.target.into();
        let mut shown = Vec::new();
        cells(&window.layout, &mut |pane, _| shown.push(pane));
        // A window that is smaller has a border, and dots behind that.
        let rows = context
            .client
            .and_then(|id| self.clients.get(&id))
            .map_or(0, |client| self.status_rows_of(client));
        let area = screen.h.saturating_sub(rows);
        let dot = self
            .text(place, "fill-character")
            .chars()
            .next()
            .unwrap_or('·');
        if !view.bigger {
            screen.fill(
                0,
                view.top,
                screen.w,
                area,
                Glyph::new(dot, Look::default()),
            );
        } else if view.w < screen.w || view.h < area {
            screen.fill(
                view.w,
                view.top,
                screen.w - view.w,
                area,
                Glyph::new(dot, Look::default()),
            );
            screen.fill(
                0,
                view.top + view.h,
                screen.w,
                area - view.h,
                Glyph::new(dot, Look::default()),
            );
        }
        self.draw_borders(screen, view, context, &shown, area);
        for id in shown {
            self.draw_pane(screen, view, id, context);
        }
    }

    fn draw_borders(
        &self,
        screen: &mut Screen,
        view: &View,
        context: &Context,
        shown: &[u32],
        area: usize,
    ) {
        let Some(window) = context.target.window.and_then(|id| self.windows.get(&id)) else {
            return;
        };
        let place: Place = context.target.into();
        let (w, h) = (window.w, window.h);
        // One more row and column for the border of a window that is smaller than the terminal.
        let (all_w, all_h) = (w + 1, h + 1);
        let mut owner: Vec<Option<u32>> = vec![None; all_w * all_h];
        for &id in shown {
            let Some(pane) = self.panes.get(&id) else {
                continue;
            };
            let (pane_w, pane_h) = pane.size();
            for y in pane.y..(pane.y + pane_h).min(h) {
                owner[y * all_w + pane.x.min(w)..y * all_w + (pane.x + pane_w).min(w)]
                    .fill(Some(id));
            }
        }
        let (right, below) = (screen.w > w && !view.bigger, area > h && !view.bigger);
        let is_border = |x: isize, y: isize| {
            if x < 0 || y < 0 {
                return false;
            }
            let (x, y) = (x as usize, y as usize);
            let inside = x < w + usize::from(right) && y < h + usize::from(below);
            inside && owner[y * all_w + x].is_none()
        };
        let active = window.active;
        let of = |pane: u32| Context {
            target: Target {
                pane: Some(pane),
                ..context.target
            },
            ..context.clone()
        };
        let looks: Vec<(u32, Look)> = shown
            .iter()
            .map(|&pane| {
                (
                    pane,
                    self.look(
                        &of(pane),
                        if pane == active {
                            "pane-active-border-style"
                        } else {
                            "pane-border-style"
                        },
                    ),
                )
            })
            .collect();
        let plain = self.look(context, "pane-border-style");
        let look_of = |pane: u32| {
            looks
                .iter()
                .find(|(id, _)| *id == pane)
                .map_or(plain, |(_, look)| *look)
        };
        let kind = self.text(place, "pane-border-lines");
        let marks = self.text(place, "pane-border-indicators");
        let (coloured, arrows) = (
            matches!(marks, "colour" | "both"),
            matches!(marks, "arrows" | "both"),
        );
        let names = self.names(window.id);
        let Some(own) = self.panes.get(&active) else {
            return;
        };
        let (own_w, own_h) = own.size();
        let around = |pane: &crate::model::Pane, x: usize, y: usize| {
            let (w, h) = pane.size();
            (pane.x.saturating_sub(1)..=pane.x + w).contains(&x)
                && (pane.y.saturating_sub(1)..=pane.y + h).contains(&y)
        };
        // A line with names belongs to the pane that it names.
        let other_name = match names {
            Names::Off => None,
            Names::Top => Some(own.y + own_h),
            Names::Bottom => own.y.checked_sub(1),
        };
        let beside = |x: usize, y: usize| {
            around(own, x, y) && !(other_name == Some(y) && (own.x..own.x + own_w).contains(&x))
        };
        let marked = self
            .marked()
            .and_then(|marked| marked.pane)
            .filter(|id| shown.contains(id))
            .and_then(|id| self.panes.get(&id));
        for y in 0..h + usize::from(below) {
            for x in 0..w + usize::from(right) {
                let (ix, iy) = (x as isize, y as isize);
                if !is_border(ix, iy) {
                    continue;
                }
                let mut sides = 0;
                for (side, dx, dy) in [(UP, 0, -1), (DOWN, 0, 1), (LEFT, -1, 0), (RIGHT, 1, 0)] {
                    if is_border(ix + dx, iy + dy) {
                        sides |= side;
                    }
                }
                // What is around a small window belongs to no pane.
                let outside = x == w || y == h;
                let mut is_active = !outside && beside(x, y);
                let mut is_marked = !outside && marked.is_some_and(|pane| around(pane, x, y));
                // Of two panes, each has one half of the line between them.
                if coloured
                    && is_active
                    && names == Names::Off
                    && shown.len() == 2
                    && x < w
                    && y < h
                {
                    let other = shown
                        .iter()
                        .find(|&&id| id != active)
                        .and_then(|id| self.panes.get(id));
                    if let Some(other) = other {
                        let first = (own.x, own.y) < (other.x, other.y);
                        // Where the layout has them in another order than the window, the line is not shared.
                        let order = |id| window.panes.iter().position(|&pane| pane == id);
                        let shared = first == (order(active) < order(other.id));
                        let across = own.x == other.x;
                        let on_line = if across {
                            x < w && y >= own.y.max(other.y) - 1 && y < own.y.max(other.y)
                        } else {
                            x + 1 == own.x.max(other.x)
                        };
                        if on_line && shared {
                            let in_first = if across { x <= w / 2 } else { y <= h / 2 };
                            is_active = in_first == first;
                            is_marked = marked.is_some_and(|pane| (pane.id == active) == is_active);
                        }
                    }
                }
                let mut look = if is_active { look_of(active) } else { plain };
                if is_marked {
                    look.attrs ^= cell::REVERSE;
                }
                let mut c = if outside {
                    joint(if kind == "number" { "single" } else { kind }, sides)
                } else if kind == "number" {
                    let near = [
                        (x.checked_sub(1), Some(y)),
                        (Some(x), y.checked_sub(1)),
                        (Some(x + 1), Some(y)),
                        (Some(x), Some(y + 1)),
                    ];
                    let pane = near
                        .iter()
                        .filter_map(|&(x, y)| owner.get(y? * all_w + x?).copied().flatten())
                        .next();
                    pane.and_then(|pane| char::from_digit((self.pane_number(pane) % 10) as u32, 10))
                        .unwrap_or('*')
                } else {
                    joint(kind, sides)
                };
                if arrows && !outside && beside(x, y) {
                    if y + 1 == own.y && x == own.x + 1 {
                        c = '↓';
                    }
                    if y == own.y + own_h && x == own.x + 1 {
                        c = '↑';
                    }
                    if x + 1 == own.x && y == own.y + 1 {
                        c = '→';
                    }
                    if x == own.x + own_w && y == own.y + 1 {
                        c = '←';
                    }
                }
                self.put_seen(screen, view, x, y, Glyph::new(c, look), right || below);
            }
        }
        if names == Names::Off {
            return;
        }
        for &id in shown {
            let Some(pane) = self.panes.get(&id) else {
                continue;
            };
            let (pane_w, pane_h) = pane.size();
            let row = if names == Names::Top {
                pane.y.checked_sub(1)
            } else {
                Some(pane.y + pane_h).filter(|&row| row < h)
            };
            let Some(row) = row else { continue };
            let base = if id == active { look_of(active) } else { plain };
            let context = of(id);
            let text = self.expand_time(
                &context,
                self.text(context.target.into(), "pane-border-format"),
            );
            let room = pane_w.saturating_sub(2 + usize::from(pane_w > 4) * 2);
            let used = status::pieces(&text)
                .iter()
                .filter_map(|piece| piece.ok())
                .map(crate::text::columns)
                .sum::<usize>();
            // A name has all of the room, and the line goes on behind it.
            for (at, glyph) in status::lay_out(&text, &base, room)
                .glyphs
                .iter()
                .enumerate()
            {
                let line = Glyph::new(joint(kind, LEFT | RIGHT), base);
                let glyph = if glyph.ch == ' ' && at >= used {
                    line
                } else {
                    *glyph
                };
                self.put_seen(screen, view, pane.x + 2 + at, row, glyph, false);
            }
        }
    }

    fn put_seen(
        &self,
        screen: &mut Screen,
        view: &View,
        x: usize,
        y: usize,
        glyph: Glyph,
        past: bool,
    ) {
        let (Some(x), Some(y)) = (x.checked_sub(view.x), y.checked_sub(view.y)) else {
            return;
        };
        if !past && (x >= view.w || y >= view.h) {
            return;
        }
        screen.put(x, y + view.top, screen.w, &[glyph]);
    }

    /// `pane-colours` as a pane has it.
    pub fn colours_of(&self, pane: &Pane) -> BTreeMap<u8, Colour> {
        let all = self.array(self.place_of_pane(pane.id), "pane-colours");
        all.iter()
            .filter_map(|(index, name)| Some((u8::try_from(*index).ok()?, Colour::parse(name)?)))
            .collect()
    }

    /// How text without a look of its own is in a pane.
    fn base_of(&self, pane: &Pane, context: &Context) -> Look {
        let own = pane
            .vt
            .own_colors()
            .map(|color| color.map(|color| Colour::Rgb(color.r, color.g, color.b)));
        let mut base = self.look(context, "window-style");
        if self
            .windows
            .get(&pane.window)
            .is_some_and(|window| window.active == pane.id)
        {
            base = cell::over(self.look(context, "window-active-style"), &base);
        }
        Look {
            fg: own[0].unwrap_or(base.fg),
            bg: own[1].unwrap_or(base.bg),
            ..Look::default()
        }
    }

    fn draw_pane(&self, screen: &mut Screen, view: &View, id: u32, context: &Context) {
        let Some(pane) = self.panes.get(&id) else {
            return;
        };
        let (w, h) = pane.size();
        let context = Context {
            target: Target {
                pane: Some(id),
                ..context.target
            },
            ..context.clone()
        };
        let base = self.base_of(pane, &context);
        let colours = self.colours_of(pane);
        // The place in the history has the colors of the terminal.
        let label = match pane.mode() {
            Some(Mode::Copy(copy)) => w.saturating_sub(copy.position(self).chars().count()),
            _ => w,
        };
        let picture = pane.mode().map(|mode| mode.picture(self, pane, &context));
        let mut link = (0, 0);
        for y in 0..h {
            let Some(row) = (pane.y + y).checked_sub(view.y).filter(|&row| row < view.h) else {
                continue;
            };
            let mut glyphs = match &picture {
                Some(picture) => picture.row(y).to_vec(),
                None => history::glyphs(&pane.vt, pane.row(y)),
            };
            for (x, glyph) in glyphs.iter_mut().enumerate() {
                if y > 0 || x < label {
                    recolour(&mut glyph.look, pane, &colours);
                }
                if picture.is_none() {
                    if pane.vt.reversed() {
                        glyph.look.attrs ^= cell::REVERSE;
                    }
                    if glyph.look.link != 0 {
                        if link.0 != glyph.look.link {
                            // Two panes can have the same number, and so each has its own ones on the terminal.
                            let outside = (id << 16 ^ id >> 16 ^ glyph.look.link).max(1);
                            let address = pane
                                .vt
                                .link(glyph.look.link)
                                .map(|(_, address)| crate::text::address(address));
                            let is_known = address.is_some_and(|address| {
                                screen
                                    .links
                                    .entry(outside)
                                    .or_insert_with(|| address.clone())
                                    == &address
                            });
                            link = (glyph.look.link, if is_known { outside } else { 0 });
                        }
                        glyph.look.link = link.1;
                    }
                }
                glyph.look = cell::over(glyph.look, &base);
            }
            put_row(screen, view, pane.x, w, row, &glyphs);
        }
        let place = |x: usize, y: usize, w: usize| {
            let (x, y) = (
                (pane.x + x).checked_sub(view.x)?,
                (pane.y + y).checked_sub(view.y)?,
            );
            (x + w <= view.w && y < view.h).then_some((x, y + view.top))
        };
        if let Some(client) = context.client.filter(|_| picture.is_none()) {
            self.put_pictures(screen, pane, client, &place);
        }
    }

    /// Put the pictures of a pane on a screen, where `place` says. A terminal without sixels has a text for each.
    pub fn put_pictures(
        &self,
        screen: &mut Screen,
        pane: &Pane,
        client: u32,
        place: &dyn Fn(usize, usize, usize) -> Option<(usize, usize)>,
    ) {
        let Some(client) = self.clients.get(&client) else {
            return;
        };
        let strips = pane.vt.strips();
        let cell = client.pixels().unwrap_or(crate::panes::HOST_CELL);
        // One for which a frame has no room beside the others in it has a text too.
        let mut points = BTreeMap::new();
        if client.terminal.can(terminal::SIXEL) {
            for strip in &strips {
                *points.entry(strip.number).or_insert(0) += strip.w * cell.0 * cell.1;
            }
            points.retain(|_, points| {
                let fits = screen.picture_points + *points <= libvt::POINTS;
                if fits {
                    screen.picture_points += *points;
                }
                fits
            });
        }
        let pieces: BTreeSet<_> = strips
            .iter()
            .map(|strip| (strip.number, strip.piece, strip.y))
            .collect();
        for strip in &strips {
            let Some((x, y)) = place(strip.x, strip.y, strip.w)
                .filter(|&(x, y)| x + strip.w <= screen.w && y < screen.h)
            else {
                continue;
            };
            let cells = &mut screen.cells[y * screen.w + x..][..strip.w];
            if points.contains_key(&strip.number) {
                // Panes count their pictures each for themselves.
                let number = [pane.id, strip.number, strip.piece as u32]
                    .iter()
                    .fold(0x811c_9dc5_u32, |sum, &n| {
                        (sum ^ n).wrapping_mul(0x0100_0193).rotate_left(15)
                    })
                    | 1 << 31;
                let piece = terminal::Piece {
                    picture: strip.picture.clone(),
                    row: strip.piece,
                    cell,
                };
                for cell in cells {
                    cell.look.link = number;
                }
                screen.pictures.insert(number, piece);
                continue;
            }
            let is_first = !pieces.contains(&(
                strip.number,
                strip.piece.wrapping_sub(1),
                strip.y.wrapping_sub(1),
            ));
            let rows = || {
                (0..)
                    .take_while(|n| pieces.contains(&(strip.number, strip.piece + n, strip.y + n)))
                    .count()
            };
            let text = if is_first {
                format!("SIXEL IMAGE ({}x{})", strip.w, rows())
            } else {
                String::new()
            };
            for (cell, ch) in cells
                .iter_mut()
                .zip(text.chars().chain(std::iter::repeat('+')))
            {
                *cell = Glyph::new(ch, Look::default());
            }
        }
    }
}

/// Put a row of a pane where the client shows it.
fn put_row(screen: &mut Screen, view: &View, x: usize, w: usize, row: usize, glyphs: &[Glyph]) {
    let skip = view.x.saturating_sub(x);
    if skip < w {
        screen.put(x + skip - view.x, row + view.top, view.w, &glyphs[skip..]);
    }
}

/// The colors that a program, or else the user, put for those with a number. Bold text has the bright ones.
pub fn recolour(look: &mut Look, pane: &Pane, colours: &BTreeMap<u8, Colour>) {
    let bold = look.attrs & cell::BOLD != 0;
    for (colour, bright) in [(&mut look.fg, bold), (&mut look.bg, false)] {
        let index = match *colour {
            Colour::Basic(n) if bright && n < 8 => n + 8,
            Colour::Basic(n) | Colour::Indexed(n) => n,
            _ => continue,
        };
        let changed = pane
            .vt
            .changed_color(index)
            .map(|color| Colour::Rgb(color.r, color.g, color.b));
        if let Some(new) = changed.or_else(|| colours.get(&index).copied()) {
            *colour = new;
        }
    }
}

/// DECSCUSR for a style of the cursor.
fn shape(name: &str) -> u8 {
    [
        "default",
        "blinking-block",
        "block",
        "blinking-underline",
        "underline",
        "blinking-bar",
        "bar",
    ]
    .iter()
    .position(|&known| known == name)
    .unwrap_or(0) as u8
}
