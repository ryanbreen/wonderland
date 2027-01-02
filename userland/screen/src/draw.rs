//! What a display shows: its regions with their windows and captions, the status line, and messages.
use crate::{
    format::{self, Place, STANDOUT},
    model::{Hard, Id, Over, Region, Session, Timer, Window},
};
use bu_mux::{
    cell::{self, Glyph, Look},
    history, terminal,
    terminal::Screen,
};
use std::time::{Duration, Instant};

/// While a program writes without end, its displays see a frame each time that this has passed.
const FRAME: Duration = Duration::from_millis(16);

/// What the last frame of a display came from, if it showed one window and nothing else. Most frames change a row or two, and
/// only those are made anew then.
pub struct Seen {
    from: Basis,
    rares: (usize, usize),
    cells: Vec<libvt::Cell>,
}

/// The window, its size, whether it is reversed, and the place of its region with the part that is in it.
type Basis = (Id, (usize, usize), bool, [usize; 6]);

/// The caption, if no one is asked for.
pub const CAPTION: &str = "%4n %t";

impl Session {
    /// Where the status line is, if the display has a row for it.
    pub fn status_row(&self, id: Id) -> Option<usize> {
        let display = self.displays.get(&id)?;
        let has_own = display.hard.is_some() && !self.settings.hard_always;
        if display.h < 2 || has_own {
            return None;
        }
        match self.settings.hard {
            Hard::Last => display.h.checked_sub(1),
            Hard::First => Some(0),
            _ => None,
        }
    }

    /// Give the regions of a display their places, and the windows in them their sizes.
    pub fn arrange(&mut self, id: Id) {
        if self.in_status_line(id) {
            self.take_message(id);
        }
        let status = self.status_row(id);
        let (always, top) = (self.settings.caption_always, self.settings.caption_top);
        let Some(display) = self.displays.get_mut(&id) else {
            return;
        };
        let rows = usize::from(status.is_some());
        let layout = &mut display.layout;
        layout.place = crate::regions::Place {
            x: 0,
            y: usize::from(status == Some(0)),
            w: display.w,
            h: display.h.saturating_sub(rows),
        };
        (layout.captions, layout.captions_top) = (
            (always || layout.regions.len() > 1) && display.h > rows + 1,
            top,
        );
        layout.arrange();
        display.dirty = true;
        // A window gets the size of its region when it comes into that, and when that gets another size. Between the two it
        // keeps the one that `width -w` gave it.
        let mut shown = Vec::new();
        for region in layout.regions.values_mut() {
            let place = region.window.map(|window| (window, region.w, region.h));
            let is_settled = std::mem::replace(&mut region.fitted, place) == place;
            shown.extend(place.map(|place| (place, is_settled)));
        }
        for &((window, w, h), is_settled) in &shown {
            // Another display keeps the size that it has, and so does another region that fits.
            let mut places = shown.iter().filter(|((other, ..), _)| *other == window);
            let fits = self.windows.get(&window).is_some_and(|window| {
                places.any(|((_, w, h), is_settled)| *is_settled || (*w, *h) == window.size())
            });
            if is_settled || fits || self.showing(window).any(|other| other.id != id) {
                continue;
            }
            self.resize_window(window, w, h);
        }
        let mut changed = Vec::new();
        let Some(display) = self.displays.get_mut(&id) else {
            return;
        };
        for region in display.layout.regions.values_mut() {
            let Some(window) = region.window.and_then(|window| self.windows.get(&window)) else {
                continue;
            };
            for over in &mut region.over {
                if let Over::Copy(copy) = over {
                    if !copy.fit(window, region.h) {
                        changed.push(window.id);
                    }
                }
            }
        }
        self.leave_changed(id, &changed);
    }

    /// Give the windows of a display the sizes of their regions, also those that had one of their own.
    pub fn refit(&mut self, id: Id) {
        if let Some(display) = self.displays.get_mut(&id) {
            for region in display.layout.regions.values_mut() {
                region.fitted = None;
            }
        }
        self.arrange(id);
    }

    pub fn arrange_all(&mut self) {
        let ids: Vec<Id> = self.displays.keys().copied().collect();
        for id in ids {
            self.arrange(id);
        }
    }

    pub fn draw_displays_due(&mut self) {
        // What was left out could have changed anything on the terminal.
        for display in self.displays.values_mut() {
            if display.peer.has_missed() {
                (display.shown, display.dirty) = (None, true);
            }
        }
        let due: Vec<Id> = self
            .displays
            .values()
            .filter(|display| {
                display.dirty
                    && !display.stopped
                    && !display.held
                    && !display.ending
                    && display.peer.keeps_up()
                    && !display.draw_due
                    && display.blanker.is_none()
            })
            .map(|display| display.id)
            .collect();
        for id in due {
            let Some(display) = self.displays.get_mut(&id) else {
                continue;
            };
            let since = display.drawn.elapsed();
            if since < FRAME && display.busy {
                display.draw_due = true;
                self.after(FRAME - since, Timer::Draw(id));
                continue;
            }
            // Two frames right after each other are a program that draws, and not a key and its echo.
            (display.busy, display.drawn, display.dirty) = (since < FRAME, Instant::now(), false);
            self.draw(id);
        }
    }

    /// How messages, captions, and the status line look.
    pub fn standout(&self) -> Look {
        self.settings
            .renditions
            .get("so")
            .and_then(|change| format::restyle(STANDOUT, change))
            .unwrap_or(STANDOUT)
    }

    /// How the row of the status line looks: beside captions, which stand out, it does not.
    fn status_look(&self, id: Id) -> Look {
        if self
            .displays
            .get(&id)
            .is_some_and(|display| display.layout.captions)
        {
            Look::default()
        } else {
            self.standout()
        }
    }

    /// What a frame of a display comes from, if that is text of one window alone.
    fn from(&self, id: Id) -> Option<Basis> {
        let display = self.displays.get(&id)?;
        let mut regions = display.layout.regions.values();
        let region = regions
            .next()
            .filter(|region| region.over.is_empty() && region.has_room())?;
        let is_simple = regions.next().is_none()
            && !display.layout.captions
            && display.message.is_none()
            && self.status_row(id).is_none()
            && self.settings.attribute_colors.is_empty();
        let window = self
            .window(region.window)
            .filter(|window| is_simple && self.may_see(display.user, window))?;
        Some((
            region.window?,
            window.vt.size(),
            window.vt.reversed(),
            [
                region.x,
                region.y,
                region.w,
                region.h,
                region.left,
                region.top,
            ],
        ))
    }

    fn draw(&mut self, id: Id) {
        self.follow_cursors(id);
        let from = self.from(id);
        let Some(display) = self.displays.get_mut(&id) else {
            return;
        };
        let (w, h, spare) = (display.w, display.h, std::mem::take(&mut display.spare));
        let is_known = display
            .shown
            .as_ref()
            .is_some_and(|shown| (shown.w, shown.h) == (w, h))
            && spare.len() == w * h;
        let mut seen = display
            .seen
            .take()
            .filter(|seen| is_known && Some(seen.from) == from);
        let window = from.and_then(|from| self.windows.get(&from.0));
        // Which rows of the window have another text than in the last frame. A list of rare looks that began anew says nothing of that.
        let rows: Option<Vec<bool>> = seen
            .as_mut()
            .zip(window)
            .filter(|(seen, window)| window.vt.looks_as_with(seen.rares))
            .map(|(seen, window)| {
                seen.rares = window.vt.rare_count();
                let old = seen
                    .cells
                    .chunks_exact_mut(window.vt.size().0.max(1))
                    .enumerate();
                old.map(|(y, old)| {
                    let new = window.vt.row(y);
                    let changed = old != new;
                    if changed {
                        old.copy_from_slice(new);
                    }
                    changed
                })
                .collect()
            });
        if rows.is_none() {
            seen = from.zip(window).map(|(from, window)| Seen {
                from,
                rares: window.vt.rare_count(),
                cells: (0..from.1 .1)
                    .flat_map(|y| window.vt.row(y))
                    .copied()
                    .collect(),
            });
        }
        let Some(display) = self.displays.get(&id) else {
            return;
        };
        let mut screen = if rows.is_some() {
            Screen {
                w,
                h,
                cells: spare,
                ..Screen::default()
            }
        } else {
            Screen::within(spare, w, h)
        };
        let mut fresh: Option<Duration> = None;
        let sooner = |fresh: &mut Option<Duration>, more: Option<Duration>| {
            *fresh = [*fresh, more].into_iter().flatten().min()
        };
        for (&number, region) in &display.layout.regions {
            let focus = number == display.layout.focus;
            let cursor = if region.has_room() {
                self.draw_region(id, region, &mut screen, focus, rows.as_deref())
            } else {
                None
            };
            if focus {
                screen.cursor = cursor;
            }
            if display.layout.captions {
                let y = if display.layout.captions_top {
                    region.y.wrapping_sub(1)
                } else {
                    region.y + region.h
                };
                let place = Place {
                    display: Some(id),
                    window: region.window,
                    focus,
                    copies: region.copies(),
                    width: Some(region.w),
                    base: self.standout(),
                    ..Place::of(None)
                };
                let (glyphs, again) = self.expand(place, &self.settings.caption);
                sooner(&mut fresh, again);
                screen.fill(region.x, y, region.w + 1, 1, Glyph::space(self.standout()));
                screen.put(region.x, y, region.x + region.w, &glyphs);
            }
            // The line between this one and the next one.
            if region.x + region.w < display.w {
                screen.fill(
                    region.x + region.w,
                    region.y,
                    1,
                    region.h,
                    Glyph::space(self.standout()),
                );
            }
        }
        let base = self.status_look(id);
        let place = Place {
            display: Some(id),
            focus: false,
            width: Some(display.w),
            base,
            copies: display.region().copies(),
            ..Place::of(display.window())
        };
        let string = &self.settings.hard_string;
        if let Some(row) = self.status_row(id) {
            let (glyphs, again) = self.expand(place, string);
            sooner(&mut fresh, again);
            screen.fill(0, row, display.w, 1, Glyph::space(base));
            screen.put(0, row, display.w, &glyphs);
        }
        // Text for the title or the status line that the terminal has itself.
        let own = display.hard.as_ref().filter(|_| !self.settings.hard_always);
        let mut title = None;
        let mut news = None;
        if own.is_none() && self.settings.hard == Hard::Message {
            // Without such a line it is a message whenever it is another one.
            let (glyphs, again) = self.expand(
                Place {
                    width: None,
                    ..place
                },
                string,
            );
            sooner(&mut fresh, again);
            news = Some(format::plain(&glyphs)).filter(|text| *text != display.hard_shown);
        }
        if let Some(own) = own {
            let text = match &display.message {
                Some(message) if message.in_title => message.text.clone(),
                _ => {
                    let (glyphs, again) = self.expand(
                        Place {
                            width: None,
                            ..place
                        },
                        string,
                    );
                    sooner(&mut fresh, again);
                    format::plain(&glyphs)
                }
            };
            if text != display.hard_shown {
                title = Some((own.clone(), text));
            }
        }
        if let Some(message) = display.message.as_ref().filter(|message| !message.in_title) {
            if let Some(y) = self.status_row(id).filter(|_| self.in_status_line(id)) {
                // The cursor stays in the window.
                screen.fill(0, y, display.w, 1, Glyph::space(base));
                screen.put(0, y, display.w, &format::glyphs(&message.text, base));
            } else {
                let glyphs = format::glyphs(&message.text, self.standout());
                let y = display.h.saturating_sub(1);
                let end = glyphs.len().min(display.w);
                screen.fill(0, y, end + 2, 1, Glyph::space(Look::default()));
                screen.put(0, y, display.w, &glyphs);
                screen.cursor = Some((end.min(display.w.saturating_sub(1)), y));
            }
        }
        if display.mouse {
            screen.mouse = screen.mouse.max(1000);
        }
        if let Some(press) = &display.pressed {
            // The end of a press is told to the program that knows of its begin, and typed to nobody.
            screen.mouse = screen
                .mouse
                .max(
                    self.window(press.window)
                        .map_or(0, |window| window.vt.mouse_mode()),
                )
                .max(1000);
        }
        screen.pastes = display.region().over.is_empty()
            && self
                .window(display.window())
                .is_some_and(|window| window.vt.bracketed_paste());
        let Some(display) = self.displays.get_mut(&id) else {
            return;
        };
        // The same for the rows of the terminal.
        let rows = rows.zip(from).map(|(rows, (.., [_, y, _, _, _, top]))| {
            (0..h)
                .map(|row| row >= y && rows.get(row - y + top) == Some(&true))
                .collect::<Vec<bool>>()
        });
        let bytes = terminal::update(
            &display.terminal,
            display.shown.as_mut(),
            &screen,
            rows.as_deref(),
        );
        display.mouse_now = screen.mouse;
        if let Some(([start, end, _], text)) = title {
            display.send_raw(
                &[
                    &start[..],
                    text.replace(|c: char| c.is_control(), "").as_bytes(),
                    &end,
                ]
                .concat(),
            );
            display.hard_shown = text;
        }
        display.send_raw(&bytes);
        display.spare = display
            .shown
            .take()
            .map(|old| old.cells)
            .unwrap_or_default();
        // The next frame begins with the same glyphs. Rows that moved are all between two that changed.
        match rows {
            Some(rows) => {
                if let (Some(first), Some(last)) = (
                    rows.iter().position(|row| *row),
                    rows.iter().rposition(|row| *row),
                ) {
                    display.spare[first * w..(last + 1) * w]
                        .copy_from_slice(&screen.cells[first * w..(last + 1) * w]);
                }
            }
            None => {
                if seen.is_some() {
                    display.spare.clone_from(&screen.cells);
                }
            }
        }
        (display.shown, display.seen) = (Some(screen), seen);
        if let Some(text) = news {
            display.hard_shown.clone_from(&text);
            if !text.is_empty() {
                self.tell(id, &text);
            }
        }
        // The time and the like go on by themselves.
        if let Some(wait) = fresh {
            let at = Instant::now() + wait;
            let Some(display) = self.displays.get_mut(&id) else {
                return;
            };
            if display
                .status_due
                .is_none_or(|due| due > at || due <= Instant::now())
            {
                display.status_due = Some(at);
                self.after(wait, Timer::Status(id));
            }
        }
    }

    /// Move the part of a big window that a small region shows, so that the cursor is in it.
    fn follow_cursors(&mut self, id: Id) {
        let Some(display) = self.displays.get_mut(&id) else {
            return;
        };
        for region in display.layout.regions.values_mut() {
            let Some(window) = region.window.and_then(|window| self.windows.get(&window)) else {
                continue;
            };
            let ((w, h), (x, y)) = (window.vt.size(), window.vt.cursor());
            let follow = |from: usize, at: usize, size: usize, room: usize| {
                if size <= room {
                    0
                } else {
                    from.min(at)
                        .max((at + 1).saturating_sub(room))
                        .min(size - room)
                }
            };
            region.top = follow(region.top, y, h, region.h);
            region.left = follow(region.left, x, w, region.w);
        }
    }

    /// Draw a region without its caption, and if some `rows` of its window are given, only those. The answer is where its cursor is.
    fn draw_region(
        &self,
        id: Id,
        region: &Region,
        screen: &mut Screen,
        focus: bool,
        rows: Option<&[bool]>,
    ) -> Option<(usize, usize)> {
        let mut cursor = Some((region.x, region.y));
        let user = self.displays.get(&id)?.user;
        if let Some(window) = self.window(region.window) {
            if self.may_see(user, window) {
                cursor = self.draw_window(window, region, screen, focus, rows);
            } else {
                let text = format!(
                    "window {}: read permission denied (user {})",
                    window.number, self.users[user].name
                );
                screen.put(
                    region.x,
                    region.y,
                    region.x + region.w,
                    &format::glyphs(&text, Look::default()),
                );
            }
        }
        for over in &region.over {
            let mut lines = |rows: Vec<Vec<Glyph>>| {
                screen.fill(
                    region.x,
                    region.y,
                    region.w,
                    region.h,
                    Glyph::space(Look::default()),
                );
                for (y, row) in rows.iter().enumerate().take(region.h) {
                    screen.put(region.x, region.y + y, region.x + region.w, row);
                }
            };
            match over {
                Over::Pages(pages) => {
                    let rows = pages.rows(region.w, region.h).0;
                    lines(
                        rows.iter()
                            .map(|row| format::glyphs(row, Look::default()))
                            .collect(),
                    );
                    cursor = Some((region.x, region.y + region.h.saturating_sub(1)));
                }
                Over::Windows(list) => {
                    let (rows, at) = self.draw_windows(id, list, region.w, region.h, focus);
                    lines(rows);
                    cursor = Some(if list.typing {
                        (
                            region.x
                                + (8 + bu_mux::text::width(&list.wanted))
                                    .min(region.w.saturating_sub(1)),
                            region.y + region.h.saturating_sub(1),
                        )
                    } else {
                        (
                            region.x,
                            region.y + at.unwrap_or(2).min(region.h.saturating_sub(1)),
                        )
                    });
                }
                Over::Displays(list) => {
                    let (rows, at) = self.draw_displays(user, list, region.w, region.h);
                    lines(rows);
                    cursor = Some((
                        region.x,
                        region.y + at.unwrap_or(2).min(region.h.saturating_sub(1)),
                    ));
                }
                Over::Copy(copy) => {
                    if let Some(window) = self
                        .window(region.window)
                        .filter(|window| self.may_see(user, window))
                    {
                        let (mut rows, at) = copy.draw(window, region.w, region.h);
                        for glyph in rows.iter_mut().flatten() {
                            self.wear(glyph);
                        }
                        lines(rows);
                        cursor = Some((region.x + at.0, region.y + at.1));
                    }
                }
                Over::Prompt(prompt) => {
                    let (text, at) = prompt.shown(region.w);
                    let y = (region.y + region.h).saturating_sub(1);
                    let glyphs = format::glyphs(&text, self.standout());
                    let end = glyphs.len();
                    screen.fill(
                        region.x,
                        y,
                        (end + 2).min(region.w),
                        1,
                        Glyph::space(Look::default()),
                    );
                    screen.put(region.x, y, region.x + region.w, &glyphs);
                    cursor = Some((region.x + at.min(region.w.saturating_sub(1)), y));
                }
            }
        }
        cursor
    }

    fn draw_window(
        &self,
        window: &Window,
        region: &Region,
        screen: &mut Screen,
        focus: bool,
        rows: Option<&[bool]>,
    ) -> Option<(usize, usize)> {
        let (w, h) = window.vt.size();
        let mut glyphs = Vec::with_capacity(w);
        for y in 0..region.h {
            let row = y + region.top;
            if row > h {
                break;
            }
            if rows.is_some_and(|rows| rows.get(row) != Some(&true)) {
                continue;
            }
            // A bigger region shows where the window ends.
            if row == h {
                screen.fill(
                    region.x,
                    region.y + y,
                    w.min(region.w),
                    1,
                    Glyph::new('-', Look::default()),
                );
                break;
            }
            glyphs.clear();
            history::glyphs_into(&window.vt, window.vt.row(row), &mut glyphs);
            for glyph in &mut glyphs {
                self.wear(glyph);
            }
            if window.vt.reversed() {
                for glyph in &mut glyphs {
                    glyph.look.attrs ^= cell::REVERSE;
                }
            }
            if region.left > 0 {
                glyphs.drain(..region.left.min(glyphs.len()));
                if let Some(first) = glyphs.first_mut().filter(|glyph| glyph.width == 0) {
                    *first = Glyph::space(first.look);
                }
            }
            screen.put(region.x, region.y + y, region.x + region.w, &glyphs);
            if w < region.w {
                screen.put(
                    region.x + w,
                    region.y + y,
                    region.x + region.w,
                    &[Glyph::new('|', Look::default())],
                );
            }
        }
        if focus {
            screen.mouse = window.vt.mouse_mode();
            screen.shape = window.vt.cursor_shape();
        }
        let (x, y) = window.vt.cursor();
        let inside = x >= region.left
            && y >= region.top
            && x - region.left < region.w
            && y - region.top < region.h;
        (window.vt.cursor_visible() && inside)
            .then(|| (region.x + x - region.left, region.y + y - region.top))
    }

    /// The look of a glyph outside: standout is reversed, and `attrcolor` can change all of them.
    pub fn wear(&self, glyph: &mut Glyph) {
        let look = &mut glyph.look;
        if look.attrs & cell::ITALICS != 0 {
            look.attrs = look.attrs & !cell::ITALICS | cell::REVERSE;
        }
        if self.settings.attribute_colors.is_empty() {
            return;
        }
        let bright = |colour: cell::Colour| matches!(colour, cell::Colour::Basic(8..=15));
        for (letter, change) in &self.settings.attribute_colors {
            let has = match letter {
                'd' => look.attrs & cell::DIM != 0,
                'u' => look.attrs & cell::UNDERSCORE != 0,
                'b' => look.attrs & cell::BOLD != 0,
                'r' | 's' => look.attrs & cell::REVERSE != 0,
                'B' => look.attrs & cell::BLINK != 0,
                'i' => bright(look.fg),
                'I' => bright(look.bg),
                _ => false,
            };
            if has {
                if let Some(changed) = format::restyle(*look, change) {
                    *look = changed;
                }
            }
        }
    }
}
