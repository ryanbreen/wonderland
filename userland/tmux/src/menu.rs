//! What lies over the panes of a client: menus, popups, and the numbers of the panes.
use crate::{
    cell::{self, Glyph, Look, Range},
    command::{Arg, Command},
    draw::{joint, View, DOWN, LEFT, RIGHT, UP},
    format::Context,
    history,
    keys::{encode, Base, Key, Modes, Mouse, CTRL},
    layout::Way,
    model::{Place, Server},
    panes::{Split, Start},
    queue::{State, Timer},
    status,
    terminal::Screen,
    text,
};
use std::{
    fs,
    hash::{BuildHasher, RandomState},
    io::{self, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    rc::Rc,
    time::Duration,
};

/// The status of who asked for a popup that goes before its program ends: that of SIGHUP.
const HUNG_UP: u32 = 128 + 1;

/// The window number of the program in a popup, which is in no window.
pub const NOWHERE: u32 = u32::MAX;

pub enum Overlay {
    Menu(Menu),
    Popup(Popup),
    Numbers(Numbers),
}

/// A box with a border.
#[derive(Clone, Default)]
pub struct Frame {
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
    pub title: String,
    pub lines: String,
    pub look: Look,
    pub border: Look,
}

pub enum Does {
    /// Commands, or the text of some.
    Run(Arg),
    /// Take the place of the last word in the prompt.
    Complete(String),
    /// Something with the popup that the menu belongs to.
    Popup(Act),
}

#[derive(Clone, Copy)]
pub enum Act {
    Close,
    Paste,
    Fill,
    Centre,
    /// Make its program that of a pane beside the active one.
    Pane(Way),
}

pub struct Item {
    pub name: String,
    pub key: Option<Key>,
    pub does: Does,
    pub off: bool,
}

pub struct Menu {
    pub frame: Frame,
    /// Nothing is a line between items.
    pub items: Vec<Option<Item>>,
    /// With the mouse it can be a line or an item that is off, which nothing marks.
    pub choice: Option<usize>,
    pub selected: Look,
    pub takes_mouse: bool,
    pub stays: bool,
    pub state: State,
    pub token: Option<u64>,
}

/// The file that an editor has, and the buffer that the text comes from: its name then, and that text.
pub struct Edits {
    path: PathBuf,
    name: String,
    before: Rc<Vec<u8>>,
}

pub struct Popup {
    pub frame: Frame,
    pub pane: u32,
    /// The place and the size that it was given, for a terminal that has room for them again.
    pub given: [usize; 4],
    /// How many times `-E` was given.
    pub closes: usize,
    pub token: Option<u64>,
    /// For an editor.
    pub edits: Option<Edits>,
    /// A drag of its border or its corner, and where it began.
    drag: Option<(bool, usize, usize)>,
    /// The menu of its border.
    menu: Option<Menu>,
}

pub struct Numbers {
    pub template: String,
    pub state: State,
    pub token: Option<u64>,
    pub number: u64,
    pub ignores_keys: bool,
}

impl Frame {
    fn draw(&self, screen: &mut Screen, separators: &[usize]) {
        let (w, h) = (self.w, self.h);
        screen.fill(self.x, self.y, w, h, Glyph::space(self.look));
        if self.lines == "none" {
            return;
        }
        let line = |sides: usize| Glyph::new(corner(&self.lines, sides), self.border);
        for x in 1..w.saturating_sub(1) {
            screen.put(self.x + x, self.y, screen.w, &[line(LEFT | RIGHT)]);
            screen.put(self.x + x, self.y + h - 1, screen.w, &[line(LEFT | RIGHT)]);
        }
        for y in 1..h.saturating_sub(1) {
            let across = separators.contains(&(y - 1));
            screen.put(
                self.x,
                self.y + y,
                screen.w,
                &[line(if across { UP | DOWN | RIGHT } else { UP | DOWN })],
            );
            screen.put(
                self.x + w - 1,
                self.y + y,
                screen.w,
                &[line(if across { UP | DOWN | LEFT } else { UP | DOWN })],
            );
            if across {
                for x in 1..w - 1 {
                    screen.put(self.x + x, self.y + y, screen.w, &[line(LEFT | RIGHT)]);
                }
            }
        }
        for (x, y, sides) in [
            (0, 0, DOWN | RIGHT),
            (w - 1, 0, DOWN | LEFT),
            (0, h - 1, UP | RIGHT),
            (w - 1, h - 1, UP | LEFT),
        ] {
            screen.put(self.x + x, self.y + y, screen.w, &[line(sides)]);
        }
        if self.title.is_empty() || w < 5 {
            return;
        }
        // Where the title has nothing, the line stays.
        let laid = status::lay_out(&self.title, &self.border, w - 4);
        for &(from, to) in &laid.used {
            screen.put(self.x + 2 + from, self.y, screen.w, &laid.glyphs[from..to]);
        }
    }
}

fn corner(kind: &str, sides: usize) -> char {
    match (kind, sides) {
        ("padded", _) => ' ',
        ("rounded", s) if s == DOWN | RIGHT => '╭',
        ("rounded", s) if s == DOWN | LEFT => '╮',
        ("rounded", s) if s == UP | RIGHT => '╰',
        ("rounded", s) if s == UP | LEFT => '╯',
        _ => joint(kind, sides),
    }
}

impl Menu {
    fn separators(&self) -> Vec<usize> {
        self.items
            .iter()
            .enumerate()
            .filter(|(_, item)| item.is_none())
            .map(|(at, _)| at)
            .collect()
    }

    fn can(&self, at: usize) -> bool {
        self.items
            .get(at)
            .and_then(Option::as_ref)
            .is_some_and(|item| !item.off)
    }

    fn go(&mut self, down: bool) {
        let count = self.items.len();
        let mut at = self.choice.unwrap_or(if down { count - 1 } else { 0 });
        for _ in 0..count {
            at = if down { at + 1 } else { at + count - 1 } % count;
            if self.can(at) {
                self.choice = Some(at);
                return;
            }
        }
    }

    /// The size for a menu with these items.
    pub fn size(items: &[Option<Item>], title: &str) -> (usize, usize) {
        let wide = |item: &Item| {
            shown_width(&item.name)
                + item
                    .key
                    .filter(|_| !item.off)
                    .map_or(0, |key| key.to_string().chars().count() + 3)
        };
        let most = items
            .iter()
            .flatten()
            .map(wide)
            .max()
            .unwrap_or(0)
            .max(shown_width(title));
        (most + 4, items.len() + 2)
    }

    fn draw(&self, screen: &mut Screen) {
        self.frame.draw(screen, &self.separators());
        let (x, w) = (self.frame.x, self.frame.w);
        for (at, item) in self.items.iter().enumerate() {
            let Some(item) = item else { continue };
            let base = if self.choice == Some(at) && !item.off {
                self.selected
            } else {
                self.frame.look
            };
            let base = if item.off {
                Look {
                    attrs: base.attrs | cell::DIM,
                    ..base
                }
            } else {
                base
            };
            let y = self.frame.y + 1 + at;
            if self.choice == Some(at) && !item.off {
                screen.fill(x + 1, y, w.saturating_sub(2), 1, Glyph::space(base));
            }
            let laid = status::lay_out(&item.name, &base, w.saturating_sub(4));
            for &(from, to) in &laid.used {
                screen.put(
                    x + 2 + from,
                    y,
                    (x + w).saturating_sub(2),
                    &laid.glyphs[from..to],
                );
            }
            if let Some(key) = item.key.filter(|_| !item.off) {
                let key: Vec<Glyph> = format!("({key})")
                    .chars()
                    .map(|c| Glyph::new(c, base))
                    .collect();
                if let Some(at) = (x + w).checked_sub(2 + key.len()) {
                    screen.put(at, y, x + w - 2, &key);
                };
            }
        }
    }
}

/// The columns of a text with styles.
fn shown_width(text: &str) -> usize {
    status::pieces(text)
        .iter()
        .filter_map(|piece| piece.ok())
        .map(text::columns)
        .sum()
}

impl Overlay {
    pub fn draw(&self, server: &Server, context: &Context, view: &View, screen: &mut Screen) {
        match self {
            Self::Menu(menu) => {
                menu.draw(screen);
                screen.cursor = None;
            }
            Self::Popup(popup) => {
                popup.frame.draw(screen, &[]);
                let Some(pane) = server.panes.get(&popup.pane) else {
                    return;
                };
                let edge = usize::from(popup.frame.lines != "none");
                let (w, h) = pane.size();
                let colours = server.colours_of(pane);
                for y in 0..h.min(popup.frame.h.saturating_sub(edge * 2)) {
                    let mut glyphs = history::glyphs(&pane.vt, pane.row(y));
                    for glyph in &mut glyphs {
                        crate::draw::recolour(&mut glyph.look, pane, &colours);
                        glyph.look = cell::over(glyph.look, &popup.frame.look);
                    }
                    screen.put(
                        popup.frame.x + edge,
                        popup.frame.y + edge + y,
                        popup.frame.x + popup.frame.w - edge,
                        &glyphs,
                    );
                }
                let inside = (
                    popup.frame.w.saturating_sub(edge * 2),
                    popup.frame.h.saturating_sub(edge * 2),
                );
                let place = |x: usize, y: usize, w: usize| {
                    (x + w <= inside.0 && y < inside.1)
                        .then_some((popup.frame.x + edge + x, popup.frame.y + edge + y))
                };
                if let Some(client) = context.client {
                    server.put_pictures(screen, pane, client, &place);
                }
                let (x, y) = pane.vt.cursor();
                screen.cursor = pane.vt.cursor_visible().then_some((
                    popup.frame.x + edge + x.min(w - 1),
                    popup.frame.y + edge + y,
                ));
                screen.shape = pane.vt.cursor_shape();
                if let Some(menu) = &popup.menu {
                    menu.draw(screen);
                    screen.cursor = None;
                }
            }
            Self::Numbers(_) => {
                screen.cursor = None;
                server.draw_numbers(context, view, screen);
            }
        }
    }

    /// The mouse mode for the terminal while this is there, or 0 if it does not matter.
    pub fn mouse(&self, on: bool) -> u16 {
        match self {
            Self::Menu(menu) if menu.takes_mouse => 1003,
            Self::Popup(Popup { menu: Some(_), .. }) => 1003,
            Self::Popup(_) if on => 1002,
            _ => 0,
        }
    }

    fn token(&self) -> Option<u64> {
        match self {
            Self::Menu(menu) => menu.token,
            Self::Popup(popup) => popup.token,
            Self::Numbers(numbers) => numbers.token,
        }
    }
}

impl crate::client::Client {
    /// What lies over the panes stays within the terminal.
    pub fn overlay_resized(&mut self) {
        let (w, h) = (self.width, self.height);
        if let Some(Overlay::Popup(popup)) = &mut self.overlay {
            popup.menu = None;
        }
        let frame = match &mut self.overlay {
            Some(Overlay::Menu(menu)) => &mut menu.frame,
            Some(Overlay::Popup(popup)) => {
                [popup.frame.x, popup.frame.y, popup.frame.w, popup.frame.h] = popup.given;
                &mut popup.frame
            }
            _ => return,
        };
        (frame.w, frame.h) = (frame.w.min(w), frame.h.min(h));
        (frame.x, frame.y) = (frame.x.min(w - frame.w), frame.y.min(h - frame.h));
    }
}

impl Server {
    fn draw_numbers(&self, context: &Context, view: &View, screen: &mut Screen) {
        let Some(window) = context.target.window.and_then(|id| self.windows.get(&id)) else {
            return;
        };
        let place: Place = context.target.into();
        for &id in &window.panes {
            if !window.shows(id) {
                continue;
            }
            let Some(pane) = self.panes.get(&id) else {
                continue;
            };
            let option = if id == window.active {
                "display-panes-active-colour"
            } else {
                "display-panes-colour"
            };
            let colour = cell::Colour::parse(self.text(place, option)).unwrap_or_default();
            let (w, h) = pane.size();
            let mut put = |x: usize, y: usize, glyph: Glyph| {
                let (Some(x), Some(y)) = (
                    (pane.x + x).checked_sub(view.x),
                    (pane.y + y).checked_sub(view.y),
                ) else {
                    return;
                };
                if x < view.w && y < view.h {
                    screen.put(x, y + view.top, screen.w, &[glyph]);
                }
            };
            let number = self.pane_number(id).to_string();
            let letters = Look {
                fg: colour,
                ..Look::default()
            };
            // A pane whose number has two digits has a letter for its key.
            let key = self.pane_key_of(id).filter(|key| key.is_alphabetic());
            let size = format!("{w}x{h}");
            if w < number.len() * 6 || h < 5 {
                if w >= number.len() {
                    let at = (w / 2).saturating_sub(number.len());
                    for (x, c) in number.chars().enumerate() {
                        put(at + x, h / 2, Glyph::new(c, letters));
                    }
                    let beside = at + number.len() + 2;
                    if let Some(key) = key.filter(|_| beside < w) {
                        put(beside, h / 2, Glyph::new(key, letters));
                    }
                }
                continue;
            }
            let (left, top) = (
                (w / 2).saturating_sub(number.len() * 3),
                (h / 2).saturating_sub(2),
            );
            crate::clock::large(&number, |x, y| {
                put(
                    left + x,
                    top + y,
                    Glyph::space(Look {
                        bg: colour,
                        ..Look::default()
                    }),
                )
            });
            if let Some(key) = key.filter(|_| top + 5 < h) {
                put(
                    left + number.len() * 6 - 2,
                    top + 5,
                    Glyph::new(key, letters),
                );
            }
            if h > 6 && w >= size.len() {
                for (x, c) in size.chars().enumerate() {
                    put(w - size.len() + x, 0, Glyph::new(c, letters));
                }
            }
        }
    }

    /// What to press for a pane: its digit, or a letter from 10 on.
    fn pane_key_of(&self, pane: u32) -> Option<char> {
        char::from_digit(u32::try_from(self.pane_number(pane)).ok()?, 36)
    }

    /// Where a box of this size goes, by `-x` and `-y`.
    pub fn box_place(
        &self,
        id: u32,
        command: &Command,
        state: &State,
        target: crate::model::Target,
        (w, h): (usize, usize),
    ) -> (usize, usize) {
        let Some(client) = self.clients.get(&id) else {
            return (0, 0);
        };
        let (all_w, all_h) = (client.width, client.height);
        let mut context = Context {
            client: Some(id),
            ..self.context(state, target)
        };
        let mut set = |name: &str, value: i64| {
            context = context.with(&format!("popup_{name}"), value.max(0).to_string())
        };
        let (iw, ih) = (w as i64, h as i64);
        set("width", iw);
        set("height", ih);
        set("centre_x", (all_w as i64 - 1) / 2 - iw / 2);
        set("centre_y", (all_h as i64 - 1) / 2 + ih / 2);
        let rows = self.status_rows_of(client) as i64;
        let on_top = self.text(target.into(), "status-position") == "top";
        let beside = if on_top {
            rows + ih
        } else {
            all_h as i64 - rows
        };
        set(
            "status_line_y",
            if rows == 0 { all_h as i64 } else { beside },
        );
        if let (Some(pane), Some(view)) = (
            target.pane.and_then(|pane| self.panes.get(&pane)),
            self.view(id),
        ) {
            let (pane_w, pane_h) = pane.size();
            let (left, top) = (
                pane.x as i64 - view.x as i64,
                (pane.y + view.top) as i64 - view.y as i64,
            );
            set("pane_left", left);
            set("pane_right", left + pane_w as i64 - iw);
            set("pane_top", top + ih);
            set("pane_bottom", top + pane_h as i64);
        }
        if let Some(mouse) = &state.mouse {
            let (x, y) = (mouse.x as i64, mouse.y as i64);
            set("mouse_x", x);
            set("mouse_y", y);
            set("mouse_centre_x", x - iw / 2);
            set("mouse_centre_y", y + ih / 2);
            // It leaves the last row of the terminal, where the status line mostly is.
            set("mouse_top", (y + ih).min(all_h as i64 - 1));
            set("mouse_bottom", y);
        }
        let window = client.lines.iter().enumerate().find_map(|(row, line)| {
            line.ranges.iter().find(|(_, _, range)| matches!(range, Range::Window(index) if Some(*index) == target.index)).map(|(from, _, _)| (*from, row))
        });
        let (window_x, window_row) = window.unwrap_or((0, 0));
        set("window_status_line_x", window_x as i64);
        set(
            "window_status_line_y",
            if on_top {
                window_row as i64 + 1 + ih
            } else {
                all_h as i64 - rows + window_row as i64
            },
        );
        let wanted = |flag: char, usual: &str| {
            let name = command.value(flag).unwrap_or("C");
            let format = match name {
                "C" => usual,
                "R" => "#{popup_pane_right}",
                "P" if flag == 'x' => "#{popup_pane_left}",
                "P" => "#{popup_pane_bottom}",
                "M" if flag == 'x' => "#{popup_mouse_centre_x}",
                "M" => "#{popup_mouse_top}",
                "W" if flag == 'x' => "#{popup_window_status_line_x}",
                "W" => "#{popup_window_status_line_y}",
                "S" => "#{popup_status_line_y}",
                other => other,
            };
            self.expand(&context, format)
                .parse::<i64>()
                .unwrap_or(0)
                .max(0) as usize
        };
        let (x, y) = (
            wanted('x', "#{popup_centre_x}"),
            wanted('y', "#{popup_centre_y}"),
        );
        (
            x.min(all_w - w.min(all_w)),
            y.saturating_sub(h).min(all_h - h.min(all_h)),
        )
    }

    /// Put a box over the panes of a client.
    pub fn show_overlay(&mut self, id: u32, overlay: Overlay) {
        self.close_overlay(id);
        if let Some(client) = self.clients.get_mut(&id) {
            client.overlay = Some(overlay);
            client.dirty = true;
        }
    }

    pub fn close_overlay(&mut self, id: u32) {
        let Some(client) = self.clients.get_mut(&id) else {
            return;
        };
        let Some(overlay) = client.overlay.take() else {
            return;
        };
        (client.dirty, client.clicks) = (true, Default::default());
        let may_write = self
            .clients
            .get(&id)
            .is_some_and(|client| self.rights(client.uid) == Some(true));
        if let Overlay::Popup(popup) = &overlay {
            let end = self.panes.get(&popup.pane).and_then(|pane| pane.ended);
            if end.is_none() {
                self.popup_status(popup.token, HUNG_UP);
            }
            self.drop_pane(popup.pane);
            if let Some(edits) = &popup.edits {
                // One that ended itself has said by its status what is to become of the text.
                if may_write && !matches!(end, Some(crate::model::End::Status(_))) {
                    self.edited(id, edits, false);
                }
                let _ = fs::remove_file(&edits.path);
            }
        }
        if let Some(token) = overlay.token() {
            self.resume(token);
        }
    }

    /// Take away a menu, and leave a popup that it belongs to.
    fn close_menu(&mut self, id: u32) {
        match self
            .clients
            .get_mut(&id)
            .and_then(|client| client.overlay.as_mut())
        {
            Some(Overlay::Popup(popup)) => popup.menu = None,
            _ => self.close_overlay(id),
        }
    }

    /// Who asked for a popup gets the status of its program.
    fn popup_status(&mut self, token: Option<u64>, status: u32) {
        let asked = token
            .and_then(|token| self.waiters.get(&token))
            .and_then(|waiter| self.clients.get_mut(&waiter.queue))
            .filter(|client| client.session.is_none());
        if let Some(client) = asked {
            client.status = status;
        }
    }

    /// The menu for the popup of a client, at the mouse.
    fn popup_menu(&mut self, id: u32, x: usize, y: usize) {
        let Some(client) = self.clients.get(&id) else {
            return;
        };
        let Some(Overlay::Popup(popup)) = &client.overlay else {
            return;
        };
        let context = Context {
            client: Some(id),
            ..self.context(&State::default(), self.current_of(id))
        };
        let item = |name: &str, key: char, act: Act| {
            Some(Item {
                name: name.to_owned(),
                key: Some(Key::char(key)),
                does: Does::Popup(act),
                off: false,
            })
        };
        let mut items = vec![item("Close", 'q', Act::Close)];
        if let Some(buffer) = self.top_buffer() {
            items.push(item(
                &format!("Paste #[underscore]{}", text::with_values(&buffer.name)),
                'p',
                Act::Paste,
            ));
        }
        items.extend([
            None,
            item("Fill Space", 'F', Act::Fill),
            item("Centre", 'C', Act::Centre),
        ]);
        // An editor's text would no more find its way back, and a program that has ended needs no pane.
        if popup.edits.is_none()
            && self
                .panes
                .get(&popup.pane)
                .is_some_and(|pane| pane.terminal.is_some())
        {
            items.extend([
                None,
                item("To Horizontal Pane", 'h', Act::Pane(Way::Row)),
                item("To Vertical Pane", 'v', Act::Pane(Way::Column)),
            ]);
        }
        let (w, h) = Menu::size(&items, "");
        if w > client.width || h > client.height {
            return;
        }
        let place: Place = context.target.into();
        let frame = Frame {
            x: x.saturating_sub(w / 2).min(client.width - w),
            y: y.min(client.height - h),
            w,
            h,
            title: String::new(),
            lines: self.text(place, "menu-border-lines").to_owned(),
            look: self.look(&context, "menu-style"),
            border: self.look(&context, "menu-border-style"),
        };
        let menu = Menu {
            frame,
            items,
            choice: None,
            selected: self.look(&context, "menu-selected-style"),
            takes_mouse: true,
            stays: false,
            state: State::default(),
            token: None,
        };
        if let Some(Overlay::Popup(popup)) = self
            .clients
            .get_mut(&id)
            .and_then(|client| client.overlay.as_mut())
        {
            popup.menu = Some(menu);
        }
    }

    fn popup_act(&mut self, id: u32, act: Act) {
        let data = self.top_buffer().map(|buffer| buffer.data.clone());
        let Some(client) = self.clients.get_mut(&id) else {
            return;
        };
        let (all_w, all_h) = (client.width, client.height);
        let Some(Overlay::Popup(popup)) = &mut client.overlay else {
            return;
        };
        let (pane, frame) = (popup.pane, &mut popup.frame);
        match act {
            Act::Close => return self.close_overlay(id),
            Act::Paste => {
                return if let Some(data) = data {
                    self.write_pane(pane, &data);
                }
            }
            Act::Pane(way) => return self.popup_to_pane(id, way),
            Act::Fill => (frame.x, frame.y, frame.w, frame.h) = (0, 0, all_w, all_h),
            Act::Centre => (frame.x, frame.y) = (all_w / 2 - frame.w / 2, all_h / 2 - frame.h / 2),
        }
        popup.given = [frame.x, frame.y, frame.w, frame.h];
        let edge = if frame.lines == "none" { 0 } else { 2 };
        let (w, h) = (frame.w - edge, frame.h - edge);
        if let Some(pane) = self
            .panes
            .get_mut(&pane)
            .filter(|pane| pane.size() != (w, h))
        {
            history::resize(&mut pane.vt, &mut pane.history, w, h);
            pane.resize_due = true;
        }
    }

    /// Put the program of a popup into a pane beside the active one, and close the popup.
    fn popup_to_pane(&mut self, id: u32, way: Way) {
        let Some(Overlay::Popup(popup)) = self
            .clients
            .get(&id)
            .and_then(|client| client.overlay.as_ref())
        else {
            return;
        };
        let (own, token) = (popup.pane, popup.token);
        let Some(beside) = self.current_of(id).pane else {
            return;
        };
        let wish = Split {
            way,
            size: None,
            before: false,
            whole: false,
            zooms: false,
        };
        match self.move_in(own, beside, &wish) {
            Ok(()) => {
                if let Some(client) = self.clients.get_mut(&id) {
                    (client.overlay, client.dirty) = (None, true);
                }
                self.popup_status(token, HUNG_UP);
                if let Some(token) = token {
                    self.resume(token);
                }
            }
            Err(message) => self.show_message(id, &message, None, false),
        }
    }

    pub fn numbers_over(&mut self, id: u32, number: u64) {
        let shown = self
            .clients
            .get(&id)
            .and_then(|client| client.overlay.as_ref());
        if matches!(shown, Some(Overlay::Numbers(numbers)) if numbers.number == number) {
            self.close_overlay(id);
        }
    }

    pub fn show_numbers(
        &mut self,
        id: u32,
        template: String,
        state: State,
        token: Option<u64>,
        time: u64,
        ignores_keys: bool,
    ) {
        let number = self.counted();
        self.show_overlay(
            id,
            Overlay::Numbers(Numbers {
                template,
                state,
                token,
                number,
                ignores_keys,
            }),
        );
        if time > 0 {
            self.after(Duration::from_millis(time), Timer::Numbers(id, number));
        }
    }

    /// Start a program in a box.
    pub fn show_popup(
        &mut self,
        id: u32,
        frame: Frame,
        start: &Start,
        session: u32,
        closes: usize,
        token: Option<u64>,
    ) -> Result<(), String> {
        let edge = if frame.lines == "none" { 0 } else { 2 };
        if frame.w <= edge || frame.h <= edge {
            return Err("popup is too small".to_owned());
        }
        let size = (frame.w - edge, frame.h - edge);
        let pane = self.new_pane(session, NOWHERE, size, start)?;
        self.show_overlay(
            id,
            Overlay::Popup(Popup {
                given: [frame.x, frame.y, frame.w, frame.h],
                frame,
                pane,
                closes,
                token,
                edits: None,
                drag: None,
                menu: None,
            }),
        );
        Ok(())
    }

    /// Change the text of a buffer with an editor in a box, which has it in a file of its own.
    pub fn edit_buffer(&mut self, id: u32, name: &str) {
        let Some(client) = self
            .clients
            .get(&id)
            .filter(|client| client.overlay.is_none() && client.control.is_none())
        else {
            return;
        };
        let (Some(session), Some(data)) = (
            client.session,
            self.buffer(name).map(|buffer| buffer.data.clone()),
        ) else {
            return;
        };
        let (all_w, all_h) = (client.width, client.height);
        let (w, h) = (all_w * 9 / 10, all_h * 9 / 10);
        let open = || loop {
            let path = Path::new("/tmp").join(format!(
                "tmux.{:08X}",
                RandomState::new().hash_one(id) as u32
            ));
            match fs::File::options()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)
            {
                Ok(file) => return Some((path, file)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(_) => return None,
            }
        };
        let Some((path, mut file)) = open() else {
            return;
        };
        let target = self.target_of(session);
        let context = Context {
            client: Some(id),
            ..Context::of(target)
        };
        let frame = Frame {
            x: all_w / 2 - w / 2,
            y: all_h / 2 - h / 2,
            w,
            h,
            title: String::new(),
            lines: self.text(target.into(), "popup-border-lines").to_owned(),
            look: self.look(&context, "popup-style"),
            border: self.look(&context, "popup-border-style"),
        };
        let start = Start {
            command: vec![format!(
                "{} {}",
                self.text(Place::default(), "editor"),
                path.display()
            )],
            path: Some("/tmp".to_owned()),
            ..Start::default()
        };
        let is_shown = file.write_all(&data).is_ok()
            && self.show_popup(id, frame, &start, session, 1, None).is_ok();
        let popup = self
            .clients
            .get_mut(&id)
            .and_then(|client| client.overlay.as_mut());
        match popup {
            Some(Overlay::Popup(popup)) if is_shown => {
                popup.edits = Some(Edits {
                    path,
                    name: name.to_owned(),
                    before: data,
                })
            }
            _ => {
                let _ = fs::remove_file(path);
            }
        }
    }

    /// The buffer gets what the editor left in the file, whatever its name is by now. When it is gone or has another text, or
    /// when the editor was cut off, a new buffer gets that.
    fn edited(&mut self, id: u32, Edits { path, name, before }: &Edits, is_done: bool) {
        let Ok(mut data) = bu_mux::files::read_now(path) else {
            return;
        };
        // Editors end the last line, and a text without that end stays without.
        if data.ends_with(b"\n") && !before.ends_with(b"\n") {
            data.pop();
        }
        if data.is_empty() || data == **before {
            return;
        }
        let own = |buffer: &&mut crate::model::Buffer| {
            Rc::ptr_eq(&buffer.data, before) || buffer.name == *name && buffer.data == *before
        };
        if let Some(buffer) = self.buffers.iter_mut().filter(|_| is_done).find(own) {
            buffer.data = Rc::new(data);
            let name = buffer.name.clone();
            return self.happened("paste-buffer-changed", Default::default(), &name);
        }
        self.add_buffer_named(None, data);
        let new = self
            .top_buffer()
            .map(|buffer| buffer.name.clone())
            .unwrap_or_default();
        self.show_message(
            id,
            &format!("The edited text of {name} is in {new}"),
            None,
            false,
        );
    }

    /// The client that has the program of a pane in a popup.
    pub fn client_of_popup(&self, pane: u32) -> Option<u32> {
        self.clients.values().find(|client| matches!(&client.overlay, Some(Overlay::Popup(popup)) if popup.pane == pane)).map(|client| client.id)
    }

    /// The program in a popup has ended.
    pub fn popup_ended(&mut self, pane: u32) {
        let end = self.panes.get(&pane).and_then(|pane| pane.ended);
        let Some(id) = self.client_of_popup(pane) else {
            return;
        };
        let closes = match self
            .clients
            .get(&id)
            .and_then(|client| client.overlay.as_ref())
        {
            Some(Overlay::Popup(popup)) => popup.closes,
            _ => 0,
        };
        let good = end == Some(crate::model::End::Status(0));
        let token = self
            .clients
            .get(&id)
            .and_then(|client| client.overlay.as_ref())
            .and_then(Overlay::token);
        if let Some(crate::model::End::Status(status)) = end {
            self.popup_status(token, status as u32);
        }
        let edits = match self
            .clients
            .get_mut(&id)
            .and_then(|client| client.overlay.as_mut())
        {
            Some(Overlay::Popup(popup)) if good => popup.edits.take(),
            _ => None,
        };
        if let Some(edits) = edits {
            self.edited(id, &edits, true);
            let _ = fs::remove_file(&edits.path);
        }
        if closes == 1 || closes > 1 && good {
            self.close_overlay(id);
        }
        if let Some(client) = self.clients.get_mut(&id) {
            client.dirty = true;
        }
    }

    pub fn overlay_key(&mut self, id: u32, key: Key) {
        let Some(client) = self.clients.get_mut(&id) else {
            return;
        };
        client.dirty = true;
        match &mut client.overlay {
            Some(
                Overlay::Menu(menu)
                | Overlay::Popup(Popup {
                    menu: Some(menu), ..
                }),
            ) => {
                if let Some(at) = menu.items.iter().position(|item| {
                    item.as_ref()
                        .is_some_and(|item| !item.off && item.key == Some(key))
                }) {
                    return self.choose_item(id, at);
                }
                match key {
                    Key {
                        mods: 0,
                        base: Base::Up | Base::Char('k'),
                    }
                    | Key {
                        mods: 0,
                        base: Base::BTab,
                    } => menu.go(false),
                    Key {
                        mods: 0,
                        base: Base::Down | Base::Char('j'),
                    } => menu.go(true),
                    Key {
                        mods: 0,
                        base: Base::Char('\t'),
                    } if matches!(
                        menu.items.iter().flatten().next().map(|item| &item.does),
                        Some(Does::Complete(_))
                    ) =>
                    {
                        // Behind the last one is nothing.
                        if menu.choice.is_some_and(|at| at + 1 < menu.items.len()) {
                            menu.go(true);
                        } else {
                            self.close_overlay(id);
                        }
                    }
                    // The word can be written on.
                    Key {
                        mods: 0,
                        base: Base::BSpace,
                    } if matches!(
                        menu.items.iter().flatten().next().map(|item| &item.does),
                        Some(Does::Complete(_))
                    ) =>
                    {
                        self.close_overlay(id)
                    }
                    Key {
                        mods: 0,
                        base: Base::Home | Base::Char('g'),
                    } => {
                        menu.choice = None;
                        menu.go(true);
                    }
                    Key {
                        mods: 0,
                        base: Base::End | Base::Char('G'),
                    } => {
                        menu.choice = None;
                        menu.go(false);
                    }
                    Key {
                        mods: 0,
                        base: Base::PPage,
                    }
                    | Key {
                        mods: CTRL,
                        base: Base::Char('b'),
                    } => {
                        for _ in 0..5 {
                            menu.go(false);
                        }
                    }
                    Key {
                        mods: 0,
                        base: Base::NPage,
                    }
                    | Key {
                        mods: CTRL,
                        base: Base::Char('f'),
                    } => {
                        for _ in 0..5 {
                            menu.go(true);
                        }
                    }
                    Key {
                        mods: 0,
                        base: Base::Char('\r'),
                    } => match menu.choice {
                        Some(at) => self.choose_item(id, at),
                        None => self.close_menu(id),
                    },
                    Key {
                        mods: 0,
                        base: Base::Char('q' | '\x1b'),
                    }
                    | Key {
                        mods: CTRL,
                        base: Base::Char('c' | 'g'),
                    } => self.close_menu(id),
                    _ => {}
                }
            }
            Some(Overlay::Popup(popup)) => {
                let pane = popup.pane;
                let ended = self.panes.get(&pane).is_none_or(|pane| pane.is_dead());
                // One that stays when its program ends goes away with these keys, also before that.
                if (popup.closes == 0 || ended)
                    && matches!(
                        key,
                        Key {
                            mods: 0,
                            base: Base::Char('\x1b')
                        } | Key {
                            mods: CTRL,
                            base: Base::Char('c')
                        }
                    )
                {
                    return self.close_overlay(id);
                }
                if ended {
                    return;
                }
                let backspace = self.key_option_at(Place::default(), "backspace");
                if let Some(own) = self.panes.get(&pane) {
                    let mut bytes = Vec::new();
                    encode(
                        key,
                        &Modes::of(&own.vt, false, false, backspace),
                        &mut bytes,
                    );
                    self.write_pane(pane, &bytes);
                }
            }
            Some(Overlay::Numbers(numbers)) => {
                if numbers.ignores_keys {
                    return;
                }
                let (template, state) = (numbers.template.clone(), numbers.state.clone());
                self.close_overlay(id);
                let Key {
                    mods: 0,
                    base: Base::Char(c @ ('0'..='9' | 'a'..='z')),
                } = key
                else {
                    return self.key_down(id, key, None, false);
                };
                let window = self.current_of(id).window;
                let found = window
                    .and_then(|window| self.windows.get(&window))
                    .and_then(|window| {
                        window
                            .panes
                            .iter()
                            .copied()
                            .find(|&pane| self.pane_key_of(pane) == Some(c))
                    });
                if let Some(pane) = found {
                    if let Some(window) = window {
                        self.unzoom(window);
                    }
                    self.run_template(
                        &template,
                        &[format!("%{pane}")],
                        State {
                            by: self.user_of(id),
                            ..state
                        },
                    );
                }
            }
            None => {}
        }
    }

    fn choose_item(&mut self, id: u32, at: usize) {
        let Some(client) = self.clients.get_mut(&id) else {
            return;
        };
        let Some(
            Overlay::Menu(menu)
            | Overlay::Popup(Popup {
                menu: Some(menu), ..
            }),
        ) = &mut client.overlay
        else {
            return;
        };
        let state = menu.state.clone();
        let item = menu
            .items
            .get_mut(at)
            .and_then(Option::take)
            .filter(|item| !item.off);
        self.close_menu(id);
        match item.map(|item| item.does) {
            Some(Does::Run(command)) => match self.list_of(&command, &None) {
                Ok(list) => self.insert(&list, self.state_for(id, state)),
                Err(message) => self.show_message(id, &message, None, false),
            },
            Some(Does::Complete(text)) => self.prompt_completed(id, &text),
            Some(Does::Popup(act)) => self.popup_act(id, act),
            None => {}
        }
    }

    pub fn overlay_mouse(&mut self, id: u32, mouse: Mouse) {
        let Some(client) = self.clients.get_mut(&id) else {
            return;
        };
        client.dirty = true;
        let (all_w, all_h) = (client.width, client.height);
        let wheel = mouse.event & 0xc0 == 0x40;
        let moves = mouse.event & 32 != 0;
        match &mut client.overlay {
            Some(
                Overlay::Menu(menu)
                | Overlay::Popup(Popup {
                    menu: Some(menu), ..
                }),
            ) => {
                // A move with no button held counts as letting go too.
                let lets_go = mouse.released || !wheel && mouse.event & 3 == 3;
                if !menu.takes_mouse {
                    if lets_go {
                        self.close_menu(id);
                    }
                    return;
                }
                let pressed = !moves && !mouse.released && !wheel;
                let frame = &menu.frame;
                let inside = mouse.x > frame.x
                    && mouse.x < frame.x + frame.w - 1
                    && mouse.y > frame.y
                    && mouse.y < frame.y + frame.h - 1;
                let ends = if menu.stays {
                    pressed || mouse.released && inside
                } else {
                    lets_go
                };
                if !ends {
                    menu.choice = inside.then(|| mouse.y - frame.y - 1);
                    return;
                }
                if !inside {
                    return self.close_menu(id);
                }
                // It runs what was chosen before. The menu may have opened with an item under the mouse, and nobody chose that one.
                match menu.choice {
                    Some(at) if menu.can(at) => self.choose_item(id, at),
                    Some(_) if menu.stays => {}
                    _ => self.close_menu(id),
                }
            }
            Some(Overlay::Popup(popup)) => {
                let frame = &mut popup.frame;
                if let Some((sizes, from_x, from_y)) = popup.drag {
                    if mouse.released {
                        popup.drag = None;
                        return;
                    }
                    if sizes {
                        let (most_w, most_h) = (all_w - frame.x, all_h - frame.y);
                        if most_w < 3 || most_h < 3 {
                            return;
                        }
                        frame.w = (mouse.x + 1).saturating_sub(frame.x).clamp(3, most_w);
                        frame.h = (mouse.y + 1).saturating_sub(frame.y).clamp(3, most_h);
                        let (pane, w, h) = (popup.pane, frame.w - 2, frame.h - 2);
                        if let Some(pane) = self.panes.get_mut(&pane) {
                            history::resize(&mut pane.vt, &mut pane.history, w, h);
                            pane.resize_due = true;
                        }
                    } else {
                        frame.x = mouse.x.saturating_sub(from_x).min(all_w - frame.w);
                        frame.y = mouse.y.saturating_sub(from_y).min(all_h - frame.h);
                    }
                    popup.given = [frame.x, frame.y, frame.w, frame.h];
                    return;
                }
                let edge = usize::from(frame.lines != "none");
                let pressed = !moves && !mouse.released && !wheel;
                let on_edge = |(x, y): (usize, usize)| {
                    edge == 1 && (x == 0 || y == 0 || x == frame.w - 1 || y == frame.h - 1)
                };
                let at = mouse
                    .x
                    .checked_sub(frame.x)
                    .zip(mouse.y.checked_sub(frame.y))
                    .filter(|&(x, y)| x < frame.w && y < frame.h);
                // The right button opens the menu, but not on the program.
                if pressed && mouse.event & 3 == 2 && at.is_none_or(on_edge) {
                    return self.popup_menu(id, mouse.x, mouse.y);
                }
                let Some((x, y)) = at else { return };
                if on_edge((x, y)) {
                    if pressed {
                        popup.drag = Some((x == frame.w - 1 && y == frame.h - 1, x, y));
                    }
                    return;
                }
                let pane = popup.pane;
                if let Some(own) = self.panes.get_mut(&pane) {
                    own.vt
                        .mouse(mouse.event, mouse.released, x - edge, y - edge);
                    let bytes: Vec<u8> = own.vt.replies.drain(..).collect();
                    self.write_pane(pane, &bytes);
                }
            }
            Some(Overlay::Numbers(_)) => {}
            None => {}
        }
    }
}
