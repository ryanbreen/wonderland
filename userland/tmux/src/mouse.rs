//! The mouse: what is under it, and which keys it makes.
use crate::{
    cell::Range,
    format::Context,
    keys::{Act, Base, Key, Mouse, Spot, CTRL, META, SHIFT},
    layout::Way,
    model::{Pane, Server, Target},
    queue::Timer,
};
use std::time::{Duration, Instant};

/// Where on the terminal of a client something happened.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Event {
    pub client: u32,
    /// The button and the modifiers, as in SGR reports.
    pub event: u8,
    pub released: bool,
    /// On the terminal, and in the window. A row of the status line is not in the window.
    pub x: usize,
    pub y: usize,
    pub window_x: usize,
    pub window_y: usize,
    pub status: Option<usize>,
    pub spot: Spot,
    pub target: Target,
}

impl Event {
    /// The place in a pane, if it is there.
    pub fn in_pane(&self, pane: &Pane) -> Option<(usize, usize)> {
        let (w, h) = pane.size();
        let (x, y) = (self.window_x.checked_sub(pane.x)?, self.window_y.checked_sub(pane.y)?);
        (self.status.is_none() && x < w && y < h).then_some((x, y))
    }

    /// The place in a pane, or the nearest one.
    pub fn near_pane(&self, pane: &Pane) -> (usize, usize) {
        let (w, h) = pane.size();
        (self.window_x.saturating_sub(pane.x).min(w - 1), self.window_y.saturating_sub(pane.y).min(h - 1))
    }
}

/// What follows the mouse while a button is down.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Drag {
    /// The end of a selection in this pane.
    Select(u32),
    /// A border, which was last seen here.
    Border(usize, usize),
}

#[derive(Default)]
pub struct Clicks {
    /// The button that is down, where it went down, and whether the mouse moved since.
    pub down: Option<(u8, Event)>,
    pub dragged: bool,
    pub drag: Option<Drag>,
    /// The mouse selects at the first (true) or the last row of a pane, and the timer that moves the text.
    pub edge: Option<(bool, u64)>,
    /// How many clicks came right after each other, and the last one.
    count: u8,
    last: Option<(u8, usize, usize, Instant)>,
    number: u64,
    pending: Option<(Key, Event)>,
}

/// Clicks that come later than this after the last one do not belong to it.
const TOGETHER: Duration = Duration::from_millis(300);

impl Server {
    /// What a place on the terminal of a client is.
    fn place(&self, id: u32, mouse: Mouse) -> Option<Event> {
        let client = self.clients.get(&id)?;
        let session = client.session?;
        let view = self.view(id)?;
        let mut event = Event {
            client: id, event: mouse.event, released: mouse.released, x: mouse.x, y: mouse.y, window_x: 0, window_y: 0, status: None, spot: Spot::Pane,
            target: Target { session: Some(session), ..Target::default() },
        };
        let rows = self.status_rows_of(client);
        let first = if view.top > 0 { 0 } else { client.height - rows };
        if (first..first + rows).contains(&mouse.y) {
            event.status = Some(mouse.y - first);
            let range = client.lines.get(mouse.y - first).and_then(|line| line.range(mouse.x));
            event.target = self.target_of(session);
            event.spot = match range.map(|(_, _, range)| range) {
                Some(Range::Left) => Spot::StatusLeft,
                Some(Range::Right) => Spot::StatusRight,
                Some(Range::Window(index)) => {
                    let window = self.sessions.get(&session)?.windows.get(index)?.window;
                    let pane = self.windows.get(&window).map(|window| window.active);
                    event.target = Target { session: Some(session), index: Some(*index), window: Some(window), pane };
                    Spot::Status
                }
                Some(Range::Pane(pane)) => { event.target = self.target_with(*pane)?; Spot::Status }
                Some(Range::Session(session)) => { event.target = self.target_of(*session); Spot::Status }
                Some(Range::User(_)) => Spot::Status,
                _ => Spot::StatusDefault,
            };
            return Some(event);
        }
        let (x, y) = (mouse.x, mouse.y.checked_sub(view.top)?);
        (event.window_x, event.window_y) = (x + view.x, y + view.y);
        let target = self.target_of(session);
        let window = self.windows.get(&target.window?)?;
        event.target = target;
        let shown = || window.panes.iter().filter(|&&pane| window.shows(pane)).filter_map(|pane| self.panes.get(pane));
        if let Some(pane) = shown().find(|pane| event.in_pane(pane).is_some()) {
            event.target.pane = Some(pane.id);
            return Some(event);
        }
        if event.window_x >= window.w || event.window_y >= window.h { return None; }
        // A border belongs to the pane before it.
        event.spot = Spot::Border;
        let before = shown().find(|pane| {
            let (w, h) = pane.size();
            (pane.x..=pane.x + w).contains(&event.window_x) && (pane.y..=pane.y + h).contains(&event.window_y)
        });
        event.target.pane = before.map(|pane| pane.id).or(target.pane);
        Some(event)
    }

    pub fn mouse(&mut self, id: u32, mouse: Mouse) {
        if self.clients.get(&id).is_some_and(|client| client.overlay.is_some()) { return self.overlay_mouse(id, mouse); }
        let button = match mouse.event & 0xc3 { n @ 0..=2 => n + 1, n if n & 0x80 != 0 => (n & 3) + 6, _ => 0 };
        let mods = [(4, SHIFT), (8, META), (16, CTRL)].iter().fold(0, |mods, &(bit, has)| if mouse.event & bit != 0 { mods | has } else { mods });
        let (moves, wheel) = (mouse.event & 32 != 0, mouse.event & 0xc0 == 0x40);
        let Some(client) = self.clients.get_mut(&id) else { return };
        let begun = client.clicks.down;
        let placed = self.place(id, mouse);
        let make = |act: Act, button: u8, spot: Spot| Key { mods, base: Base::Mouse(act, button, spot) };
        if wheel {
            let Some(event) = placed else { return };
            let act = match mouse.event & 3 { 0 => Act::WheelUp, 1 => Act::WheelDown, _ => return };
            return self.key(id, make(act, 0, event.spot), Some(event));
        }
        let Some(client) = self.clients.get_mut(&id) else { return };
        if moves {
            let Some((down, from)) = begun else {
                if let Some(event) = placed { self.key(id, make(Act::Move, 0, event.spot), Some(event)); }
                return;
            };
            client.clicks.count = 0;
            client.clicks.pending = None;
            client.clicks.dragged = true;
            // Past the edge of the window it is still about the pane where it began.
            let event = placed.unwrap_or(Event { x: mouse.x, y: mouse.y, ..from });
            match client.clicks.drag {
                Some(drag) => self.drag(id, drag, &event),
                None => self.key(id, make(Act::Drag, down, from.spot), Some(Event { target: from.target, spot: from.spot, ..event })),
            }
            return;
        }
        // Some terminals do not say which button it was.
        let released = mouse.released;
        if released {
            let Some((down, from)) = client.clicks.down.take() else { return };
            (client.clicks.drag, client.clicks.edge) = (None, None);
            let dragged = std::mem::take(&mut client.clicks.dragged);
            let event = placed.unwrap_or(Event { x: mouse.x, y: mouse.y, released: true, ..from });
            let act = if dragged { Act::DragEnd } else { Act::Up };
            return self.key(id, make(act, down, event.spot), Some(event));
        }
        let Some(event) = placed else { return };
        let clicks = &mut client.clicks;
        clicks.down = Some((button, event));
        (clicks.dragged, clicks.drag) = (false, None);
        let again = clicks.last.is_some_and(|(known, x, y, time)| (known, x, y) == (button, mouse.x, mouse.y) && time.elapsed() < TOGETHER);
        clicks.count = if again { clicks.count % 3 + 1 } else { 1 };
        clicks.last = Some((button, mouse.x, mouse.y, Instant::now()));
        clicks.pending = None;
        match clicks.count {
            2 => {
                clicks.pending = Some((make(Act::DoubleClick, button, event.spot), event));
                let number = self.counted();
                if let Some(client) = self.clients.get_mut(&id) { client.clicks.number = number; }
                self.after(TOGETHER, Timer::Click(id, number));
                self.key(id, make(Act::SecondClick, button, event.spot), Some(event));
            }
            3 => self.key(id, make(Act::TripleClick, button, event.spot), Some(event)),
            _ => self.key(id, make(Act::Down, button, event.spot), Some(event)),
        }
    }

    /// No third click came.
    pub fn click_over(&mut self, id: u32, number: u64) {
        let Some(client) = self.clients.get_mut(&id).filter(|client| client.clicks.number == number) else { return };
        if let Some((key, event)) = client.clicks.pending.take() { self.key(id, key, Some(event)); }
    }

    pub fn drag(&mut self, id: u32, drag: Drag, event: &Event) {
        match drag {
            Drag::Select(pane) => self.drag_selection(pane, event),
            Drag::Border(x, y) => {
                let Some(window) = event.target.window else { return };
                let (to_x, to_y) = (event.window_x, event.window_y);
                if event.status.is_some() || (x, y) == (to_x, to_y) { return; }
                let names = self.names(window);
                let Some(own) = self.windows.get_mut(&window) else { return };
                // The panes whose last column or row is right before the border.
                let mut found = Vec::new();
                crate::panes::cells(&own.layout, &mut |id, cell| {
                    if cell.x + cell.w == x && (cell.y..=cell.y + cell.h).contains(&y) { found.push((id, Way::Row)); }
                    if cell.y + cell.h == y && (cell.x..=cell.x + cell.w).contains(&x) { found.push((id, Way::Column)); }
                    if names == crate::layout::Names::Top && y == 0 { found.clear(); }
                });
                let mut done: Vec<Way> = Vec::new();
                for (pane, way) in found {
                    let by = match way { Way::Row => to_x as isize - x as isize, Way::Column => to_y as isize - y as isize };
                    if by != 0 && !done.contains(&way) {
                        own.layout.move_border(pane, way, by, names);
                        done.push(way);
                    }
                }
                self.fit(window);
                self.layout_changed(window);
                if let Some(client) = self.clients.get_mut(&id) { client.clicks.drag = Some(Drag::Border(to_x, to_y)); }
            }
        }
    }

    pub fn mouse_target(&self, event: &Event) -> Option<Target> {
        let target = event.target;
        let there = self.sessions.contains_key(&target.session?) && target.pane.is_none_or(|pane| self.panes.contains_key(&pane));
        there.then_some(target)
    }

    pub fn mouse_variable(&self, context: &Context, name: &str) -> Option<String> {
        let event = context.mouse?;
        let pane = event.target.pane.and_then(|pane| self.panes.get(&pane));
        let place = pane.and_then(|pane| event.in_pane(pane));
        // The line under the mouse, also in a mode that shows another part of the text.
        let line = || {
            let (pane, (x, y)) = (pane?, place?);
            Some((x, match pane.mode() { Some(mode) => mode.line(pane, y)?, None => pane.line_glyphs(pane.history.lines.len() + y) }))
        };
        Some(match name {
            "mouse_x" => event.status.map_or_else(|| place.map(|(x, _)| x), |_| Some(event.x))?.to_string(),
            "mouse_y" => event.status.map_or_else(|| place.map(|(_, y)| y), Some)?.to_string(),
            "mouse_pane" => format!("%{}", pane?.id),
            "mouse_status_line" => event.status?.to_string(),
            "mouse_status_range" => {
                let client = self.clients.get(&event.client)?;
                match &client.lines.get(event.status?)?.range(event.x)?.2 {
                    Range::Left => "left".to_owned(),
                    Range::Right => "right".to_owned(),
                    Range::Pane(_) => "pane".to_owned(),
                    Range::Window(_) => "window".to_owned(),
                    Range::Session(_) => "session".to_owned(),
                    Range::User(name) => name.clone(),
                    Range::None => return None,
                }
            }
            "mouse_line" => {
                let (_, line) = line()?;
                let mut out = String::new();
                for glyph in line { glyph.push_to(&mut out); }
                out.trim_end().to_owned()
            }
            "mouse_word" => {
                let (x, line) = line()?;
                let separators = self.text(context.target.into(), "word-separators");
                let parts = |c: char| c == ' ' || separators.contains(c);
                if x >= line.len() || parts(line[x].ch) { return None; }
                let from = line[..x].iter().rposition(|glyph| glyph.width != 0 && parts(glyph.ch)).map_or(0, |at| at + 1);
                let to = line[x..].iter().position(|glyph| glyph.width != 0 && parts(glyph.ch)).map_or(line.len(), |at| x + at);
                let mut out = String::new();
                for glyph in &line[from..to] { glyph.push_to(&mut out); }
                out
            }
            "mouse_hyperlink" => {
                let (pane, (x, y)) = (pane?, place?);
                let cell = pane.vt.cell(x, y);
                let (_, address) = pane.vt.link(pane.vt.rare(cell).link)?;
                crate::text::from_bytes(address)
            }
            _ => return None,
        })
    }
}
