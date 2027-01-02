//! Lists to choose from in a pane: sessions with their windows and panes, buffers, and clients.
use crate::{
    cell::{self, Colour, Glyph, Look},
    format::{is_true, Context},
    history,
    keys::{Base, Key, CTRL, META},
    mode::Mode,
    model::{Pane, Place, Server, Target},
    mouse::Event,
    prompt::{Flags, For, Kind, Prompt},
    queue::State,
    status,
    terminal::Screen,
    text,
};
use std::collections::BTreeSet;

mod about;
mod customize;

pub const BUFFER_FORMAT: &str = "#{t/p:buffer_created}: #{buffer_sample}";
pub const CLIENT_FORMAT: &str = "#{t/p:client_activity}: session #{session_name}";
pub const TREE_FORMAT: &str = "#{?pane_format,#{?pane_marked,#[reverse],}#{pane_current_command}#{?pane_active,*,}#{?pane_marked,M,}\
#{?#{&&:#{pane_title},#{!=:#{pane_title},#{host_short}}},: \"#{pane_title}\",},#{?window_format,#{?window_marked_flag,#[reverse],}\
#{window_name}#{window_flags}#{?#{&&:#{==:#{window_panes},1},#{&&:#{pane_title},#{!=:#{pane_title},#{host_short}}}},: \"#{pane_title}\",},\
#{session_windows} windows#{?session_grouped, (group #{session_group}: #{session_group_list}),}#{?session_attached, (attached),}}}";

/// The least number of columns for one of several previews.
const NARROW: usize = 24;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum What {
    Tree,
    Buffers,
    Clients,
    /// Options and keys, for `customize-mode`.
    Custom,
}

impl What {
    pub fn sorts(self) -> &'static [&'static str] {
        match self {
            Self::Tree => &["index", "name", "time"],
            Self::Buffers => &["time", "name", "size"],
            Self::Clients => &["name", "size", "creation", "activity"],
            Self::Custom => &["name"],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Thing {
    Session(u32),
    Window(u32, u32),
    Pane(u32, u32, u32),
    Buffer(String),
    Client(u32),
    /// The options of one kind, and one of them, or a part of one that is a list.
    Group(u8),
    Setting(u8, String, Option<u32>),
    /// A key table, and a key in it, or something about the key.
    Table(String),
    Key(String, Key, Option<u8>),
}

struct Node {
    thing: Thing,
    name: String,
    /// What stands after the name, if anything does.
    text: Option<String>,
    inside: Vec<Node>,
}

/// What a prompt of such a list asks for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ask {
    Search,
    Filter,
    Kill,
    KillTagged,
    Command,
    /// The value for an option in this kind of place, and whether for all of them, or for a part of a key.
    Set(u8, bool),
    /// Whether something goes, or is as at first, and whether all that is tagged.
    Drop(bool, bool),
}

pub struct Choose {
    what: What,
    nodes: Vec<Node>,
    /// What is shown: each with the lines in front of it.
    lines: Vec<(Thing, String)>,
    selected: Option<Thing>,
    /// What a prompt is about.
    asked: Option<Thing>,
    top: usize,
    open: BTreeSet<Thing>,
    tagged: BTreeSet<Thing>,
    sort: usize,
    reversed: bool,
    /// Options that nothing here sets for itself are left out.
    hides: bool,
    filter: String,
    /// The filter would leave nothing, so it does not count.
    unfiltered: bool,
    search: String,
    /// The last search went up, so the next goes there too.
    backwards: bool,
    preview: bool,
    /// How far the previews are moved.
    moved: isize,
    format: String,
    keys: Option<String>,
    all_grouped: bool,
    template: For,
    state: State,
    home: Target,
    pub zoomed: bool,
}

/// What `choose-tree` and the others are given.
pub struct Wish {
    pub what: What,
    pub format: String,
    pub filter: String,
    pub keys: Option<String>,
    pub sort: Option<String>,
    pub reversed: bool,
    pub preview: bool,
    pub all_grouped: bool,
    /// Whether sessions, and whether windows, begin closed.
    pub closed: (bool, bool),
    pub template: For,
    pub state: State,
    pub zooms: bool,
}

fn put_text(screen: &mut Screen, x: usize, y: usize, end: usize, text: &str, look: Look) {
    let mut glyphs = Vec::new();
    for c in text.chars() {
        cell::push(&mut glyphs, c, look);
    }
    screen.put(x, y, end, &glyphs);
}

impl Node {
    fn find(&self, thing: &Thing) -> Option<&Self> {
        if self.thing == *thing {
            return Some(self);
        }
        self.inside.iter().find_map(|node| node.find(thing))
    }

    fn walk<'a>(&'a self, out: &mut Vec<&'a Self>) {
        out.push(self);
        for node in &self.inside {
            node.walk(out);
        }
    }
}

/// How many of the rows are for the list, with a preview below it or not.
fn list_rows(what: What, count: usize, h: usize, preview: bool) -> usize {
    if !preview {
        return h;
    }
    let rows = h / 3 * 2;
    let rows = if what == What::Custom {
        h.saturating_sub(12)
    } else if rows > count {
        h / 2
    } else {
        rows
    };
    if rows < 10 || h - rows < 3 {
        h
    } else {
        rows
    }
}

impl Choose {
    pub fn name(&self) -> &'static str {
        match self.what {
            What::Tree => "tree-mode",
            What::Buffers => "buffer-mode",
            What::Clients => "client-mode",
            What::Custom => "options-mode",
        }
    }

    fn at(&self) -> usize {
        self.lines
            .iter()
            .position(|(thing, _)| Some(thing) == self.selected.as_ref())
            .unwrap_or(0)
    }

    fn node(&self, thing: &Thing) -> Option<&Node> {
        self.nodes.iter().find_map(|node| node.find(thing))
    }

    /// Lay the nodes out in lines.
    fn flatten(&mut self) {
        fn below(
            nodes: &[Node],
            open: &BTreeSet<Thing>,
            lead: &str,
            depth: usize,
            out: &mut Vec<(Thing, String)>,
        ) {
            let signs = nodes.iter().any(|node| !node.inside.is_empty());
            for (at, node) in nodes.iter().enumerate() {
                let last = at + 1 == nodes.len();
                let mut prefix = lead.to_owned();
                if depth > 0 {
                    prefix.push_str(if last { "└─> " } else { "├─> " });
                }
                let is_open = open.contains(&node.thing);
                if signs {
                    prefix.push_str(match (node.inside.is_empty(), is_open) {
                        (true, _) => "  ",
                        (_, true) => "- ",
                        _ => "+ ",
                    });
                }
                out.push((node.thing.clone(), prefix));
                if is_open {
                    let lead = if depth == 0 {
                        String::new()
                    } else {
                        format!("{lead}{}", if last { "    " } else { "│   " })
                    };
                    below(&node.inside, open, &lead, depth + 1, out);
                }
            }
        }
        self.lines.clear();
        below(&self.nodes, &self.open, "", 0, &mut self.lines);
        if !self
            .lines
            .iter()
            .any(|(thing, _)| Some(thing) == self.selected.as_ref())
        {
            // What has it may still be there.
            let around = self.selected.as_ref().and_then(|thing| {
                parents(thing)
                    .into_iter()
                    .find(|parent| self.lines.iter().any(|(thing, _)| thing == parent))
            });
            self.selected = around.or_else(|| self.lines.first().map(|(thing, _)| thing.clone()));
        }
    }

    fn go(&mut self, by: isize, wraps: bool) {
        let count = self.lines.len() as isize;
        if count == 0 {
            return;
        }
        let at = self.at() as isize + by;
        let at = if wraps {
            at.rem_euclid(count)
        } else {
            at.clamp(0, count - 1)
        };
        self.selected = Some(self.lines[at as usize].0.clone());
        self.moved = 0;
    }

    /// The things that a command is for: the tagged ones, or the selected one.
    fn meant(&self, tagged: bool) -> Vec<Thing> {
        if !tagged || self.tagged.is_empty() {
            return if tagged {
                Vec::new()
            } else {
                self.selected.clone().into_iter().collect()
            };
        }
        let mut all = Vec::new();
        for node in &self.nodes {
            node.walk(&mut all);
        }
        all.iter()
            .filter(|node| self.tagged.contains(&node.thing))
            .map(|node| node.thing.clone())
            .collect()
    }

    fn key_name(&self, server: &Server, context: &Context, line: usize) -> String {
        match &self.keys {
            Some(format) => server.expand(&context.with("line", line.to_string()), format),
            None => match line {
                0..10 => line.to_string(),
                10..36 => format!("M-{}", char::from(b'a' + (line - 10) as u8)),
                _ => String::new(),
            },
        }
    }

    pub fn picture(&self, server: &Server, context: &Context, (w, h): (usize, usize)) -> Screen {
        let mut screen = Screen::new(w, h);
        let rows = list_rows(self.what, self.lines.len(), h, self.preview);
        let selected = server.look(context, "mode-style");
        let keys: Vec<String> = (0..self.lines.len())
            .map(|line| self.key_name(server, context, line))
            .collect();
        let wide = keys.iter().map(|key| key.len()).max().unwrap_or(0) + 3;
        let now = self.at();
        for (row, (thing, prefix)) in self.lines.iter().enumerate().skip(self.top).take(rows) {
            let Some(node) = self.node(thing) else {
                continue;
            };
            let y = row - self.top;
            let mut look = if row == now {
                selected
            } else {
                Look::default()
            };
            if row == now {
                screen.fill(
                    0,
                    y,
                    w,
                    1,
                    Glyph::space(Look {
                        attrs: look.attrs,
                        ..look
                    }),
                );
            }
            let tagged = self.tagged.contains(thing);
            if tagged {
                look.attrs |= cell::BOLD;
            }
            let key = if keys[row].is_empty() {
                String::new()
            } else {
                format!("({})", keys[row])
            };
            let start = format!(
                "{key:<wide$}{prefix}{}{}{}",
                node.name,
                if tagged { "*" } else { "" },
                if node.text.is_some() { ": " } else { "" }
            );
            put_text(&mut screen, 0, y, w, &start, look);
            let from = text::width(&start);
            if from >= w {
                continue;
            }
            let line = status::lay_out(node.text.as_deref().unwrap_or_default(), &look, w - from);
            for (a, b) in line.used {
                screen.put(from + a, y, w, &line.glyphs[a..b]);
            }
        }
        if rows < h && w > 4 {
            self.draw_preview(server, context, &mut screen, rows);
        }
        screen
    }

    fn draw_preview(&self, server: &Server, context: &Context, screen: &mut Screen, top: usize) {
        let (w, h) = (screen.w, screen.h - top);
        let plain = Look::default();
        for x in 0..w {
            for y in [top, top + h - 1] {
                screen.put(x, y, w, &[Glyph::new('─', plain)]);
            }
        }
        for y in top + 1..top + h - 1 {
            for x in [0, w - 1] {
                screen.put(x, y, w, &[Glyph::new('│', plain)]);
            }
        }
        for (x, y, c) in [
            (0, top, '┌'),
            (w - 1, top, '┐'),
            (0, top + h - 1, '└'),
            (w - 1, top + h - 1, '┘'),
        ] {
            screen.put(x, y, w, &[Glyph::new(c, plain)]);
        }
        let Some(node) = self.selected.as_ref().and_then(|thing| self.node(thing)) else {
            return;
        };
        let mut title = format!(" {}", node.name);
        if let Thing::Key(_, key, _) = &node.thing {
            title = format!(" {key}");
        }
        if self.what != What::Custom {
            title.push_str(&format!(
                " (sort: {}{})",
                self.what.sorts()[self.sort],
                if self.reversed { ", reversed" } else { "" }
            ));
        }
        if !self.filter.is_empty() {
            title.push_str(if self.unfiltered {
                " (filter: no matches)"
            } else {
                " (filter: active)"
            });
        }
        title.push(' ');
        if w >= text::width(&title) + 2 {
            put_text(screen, 1, top, w, &title, plain);
            if let Some(at) = title.rfind("no matches").filter(|_| self.unfiltered) {
                let look = server.look(context, "mode-style");
                put_text(
                    screen,
                    1 + text::width(&title[..at]),
                    top,
                    w,
                    "no matches",
                    look,
                );
            }
        }
        let area = Area {
            x: 2,
            y: top + 1,
            w: w - 4,
            h: h - 2,
        };
        match &node.thing {
            thing @ (Thing::Group(_) | Thing::Setting(..) | Thing::Table(_) | Thing::Key(..)) => {
                let lines = server.told_about(self, context, thing, area.w);
                for (row, line) in lines.iter().take(area.h).enumerate() {
                    screen.put(area.x, area.y + row, area.x + area.w, line);
                }
            }
            Thing::Session(id) => {
                let Some(session) = server.sessions.get(id) else {
                    return;
                };
                let all: Vec<_> = session
                    .windows
                    .iter()
                    .filter_map(|(index, link)| {
                        server
                            .windows
                            .get(&link.window)
                            .map(|window| (*index, window))
                    })
                    .collect();
                let now = all
                    .iter()
                    .position(|(index, _)| *index == session.current)
                    .unwrap_or(0);
                let all: Vec<(String, u32)> = all
                    .iter()
                    .map(|(index, window)| (format!(" {index}:{} ", window.name), window.active))
                    .collect();
                self.draw_row(server, context, screen, &area, &all, now, true);
            }
            Thing::Window(session, index) => {
                let window = server
                    .sessions
                    .get(session)
                    .and_then(|session| session.windows.get(index))
                    .and_then(|link| server.windows.get(&link.window));
                let Some(window) = window else { return };
                let now = window
                    .panes
                    .iter()
                    .position(|&pane| pane == window.active)
                    .unwrap_or(0);
                let all: Vec<(String, u32)> = window
                    .panes
                    .iter()
                    .map(|&pane| (format!(" {} ", server.pane_number(pane)), pane))
                    .collect();
                self.draw_row(server, context, screen, &area, &all, now, false);
            }
            Thing::Pane(.., pane) => {
                if let Some(pane) = server.panes.get(pane) {
                    draw_small(screen, &area, pane);
                }
            }
            Thing::Buffer(name) => {
                let Some(buffer) = server.buffers.iter().find(|buffer| buffer.name == *name) else {
                    return;
                };
                let shown =
                    text::from_bytes(&buffer.data[..buffer.data.len().min(area.w * area.h * 8)]);
                for (row, line) in shown.split('\n').take(area.h).enumerate() {
                    let mut clean = String::new();
                    for c in line.chars() {
                        if c.is_control() {
                            text::escape_control(c, &mut clean);
                        } else {
                            clean.push(c);
                        }
                    }
                    put_text(screen, area.x, area.y + row, area.x + area.w, &clean, plain);
                }
            }
            Thing::Client(id) => {
                let Some(client) = server.clients.get(id) else {
                    return;
                };
                let pane = client
                    .session
                    .map(|session| server.target_of(session))
                    .and_then(|target| target.pane)
                    .and_then(|pane| server.panes.get(&pane));
                let rows = if area.h > client.lines.len() + 1 && !client.lines.is_empty() {
                    client.lines.len() + 1
                } else {
                    0
                };
                if let Some(pane) = pane {
                    draw_small(
                        screen,
                        &Area {
                            h: area.h - rows,
                            ..area
                        },
                        pane,
                    );
                }
                if rows == 0 {
                    return;
                }
                for x in 0..area.w {
                    screen.put(
                        area.x + x,
                        area.y + area.h - rows,
                        w,
                        &[Glyph::new('─', plain)],
                    );
                }
                for (row, line) in client.lines.iter().enumerate() {
                    screen.put(
                        area.x,
                        area.y + area.h - rows + 1 + row,
                        area.x + area.w,
                        &line.glyphs[..line.glyphs.len().min(area.w)],
                    );
                }
            }
        }
    }

    /// The previews of several panes beside each other, those around the current one.
    fn draw_row(
        &self,
        server: &Server,
        context: &Context,
        screen: &mut Screen,
        area: &Area,
        all: &[(String, u32)],
        now: usize,
        windows: bool,
    ) {
        let count = (area.w / NARROW).clamp(1, all.len().max(1));
        let most = all.len() - count.min(all.len());
        let start = if now < count {
            0
        } else if now >= most {
            most
        } else {
            now - count / 2
        };
        let start = (start as isize + self.moved).clamp(0, most as isize) as usize;
        let (left, right) = (usize::from(start > 0) * 3, usize::from(start < most) * 3);
        if area.w <= left + right + count {
            return;
        }
        let plain = Look::default();
        let mut rule = |x: usize| {
            for y in 0..area.h {
                screen.put(x, area.y + y, screen.w, &[Glyph::new('│', plain)]);
            }
        };
        if left > 0 {
            rule(area.x + 2);
        }
        if right > 0 {
            rule(area.x + area.w - 3);
        }
        let (middle, sign) = (area.y + area.h.div_ceil(2), area.y + area.h / 2);
        if left > 0 {
            put_text(screen, area.x, sign, screen.w, "<", plain);
        }
        if right > 0 {
            put_text(screen, area.x + area.w - 1, sign, screen.w, ">", plain);
        }
        let room = area.w - left - right;
        let each = room / count;
        let place: Place = context.target.into();
        for (at, (label, pane)) in all[start..].iter().take(count).enumerate() {
            let is_last = at + 1 == count;
            let x = area.x + left + at * each;
            let wide = if is_last { room - at * each } else { each };
            let Some(pane) = server.panes.get(pane) else {
                continue;
            };
            draw_small(
                screen,
                &Area {
                    x,
                    w: if is_last { wide } else { wide - 1 },
                    ..*area
                },
                pane,
            );
            if !is_last {
                for y in 0..area.h {
                    screen.put(
                        x + wide - 1,
                        area.y + y,
                        screen.w,
                        &[Glyph::new('│', plain)],
                    );
                }
            }
            let long = text::width(label);
            let option = if start + at == now {
                "display-panes-active-colour"
            } else {
                "display-panes-colour"
            };
            let look = Look {
                fg: Colour::parse(server.text(place, option)).unwrap_or_default(),
                ..plain
            };
            if each < long + 3 || area.h < 4 {
                continue;
            }
            let left = if windows {
                x + (wide - usize::from(!is_last) - long).div_ceil(2)
            } else {
                x + (each - long).div_ceil(2)
            };
            put_text(
                screen,
                left - 1,
                middle - 1,
                screen.w,
                &format!("┌{}┐", "─".repeat(long)),
                plain,
            );
            put_text(screen, left - 1, middle, screen.w, "│", plain);
            put_text(screen, left, middle, screen.w, label, look);
            put_text(screen, left + long, middle, screen.w, "│", plain);
            put_text(
                screen,
                left - 1,
                middle + 1,
                screen.w,
                &format!("└{}┘", "─".repeat(long)),
                plain,
            );
        }
    }
}

/// The things that have another one, the nearest first.
fn parents(thing: &Thing) -> Vec<Thing> {
    match thing {
        Thing::Pane(session, index, _) => {
            vec![Thing::Window(*session, *index), Thing::Session(*session)]
        }
        Thing::Window(session, _) => vec![Thing::Session(*session)],
        Thing::Setting(group, name, Some(_)) => vec![
            Thing::Setting(*group, name.clone(), None),
            Thing::Group(*group),
        ],
        Thing::Setting(group, ..) => vec![Thing::Group(*group)],
        Thing::Key(table, key, Some(_)) => vec![
            Thing::Key(table.clone(), *key, None),
            Thing::Table(table.clone()),
        ],
        Thing::Key(table, ..) => vec![Thing::Table(table.clone())],
        _ => Vec::new(),
    }
}

#[derive(Clone, Copy)]
struct Area {
    x: usize,
    y: usize,
    w: usize,
    h: usize,
}

/// The part of a pane around its cursor.
fn draw_small(screen: &mut Screen, area: &Area, pane: &Pane) {
    let (w, h) = pane.size();
    let (cx, cy) = pane.vt.cursor();
    let from = |at: usize, all: usize, seen: usize| {
        at.saturating_sub(seen / 3).min(all.saturating_sub(seen))
    };
    let (x, y) = (from(cx, w, area.w), from(cy, h, area.h));
    for row in 0..area.h.min(h) {
        let mut glyphs = history::glyphs(&pane.vt, pane.row(y + row));
        for glyph in &mut glyphs {
            glyph.look.link = 0;
        }
        if pane.vt.cursor_visible() && y + row == cy {
            if let Some(glyph) = glyphs.get_mut(cx) {
                glyph.look.attrs ^= cell::REVERSE;
            }
        }
        screen.put(
            area.x,
            area.y + row,
            area.x + area.w,
            &glyphs[x.min(glyphs.len())..],
        );
    }
}

impl Server {
    /// Show a list in a pane.
    pub fn choose(&mut self, id: u32, wish: Wish) -> Result<(), String> {
        let sort = match &wish.sort {
            Some(name) => wish
                .what
                .sorts()
                .iter()
                .position(|known| known == name)
                .unwrap_or(0),
            None => 0,
        };
        if self
            .panes
            .get(&id)
            .is_none_or(|pane| matches!(pane.mode(), Some(Mode::Choose(_))))
        {
            return Ok(());
        }
        let home = self.target_with(id).unwrap_or(wish.state.current);
        let mut open = BTreeSet::new();
        if !wish.closed.0 {
            for session in self.sessions.values() {
                open.insert(Thing::Session(session.id));
                if !wish.closed.1 {
                    open.extend(
                        session
                            .windows
                            .keys()
                            .map(|&index| Thing::Window(session.id, index)),
                    );
                }
            }
        }
        let selected = match (wish.what, home) {
            (
                What::Tree,
                Target {
                    session: Some(session),
                    index: Some(index),
                    pane: Some(pane),
                    ..
                },
            ) => Some(match wish.closed {
                (true, _) => Thing::Session(session),
                (_, true) => Thing::Window(session, index),
                _ => Thing::Pane(session, index, pane),
            }),
            _ => None,
        };
        let window = self.panes.get(&id).map(|pane| pane.window);
        let zoomed = wish.zooms
            && window
                .and_then(|window| self.windows.get(&window))
                .is_some_and(|window| !window.zoomed() && window.panes.len() > 1);
        if zoomed {
            self.zoom(id);
        }
        let mut choose = Choose {
            what: wish.what,
            nodes: Vec::new(),
            lines: Vec::new(),
            selected,
            asked: None,
            top: 0,
            open,
            tagged: BTreeSet::new(),
            sort,
            reversed: wish.reversed,
            hides: false,
            filter: wish.filter,
            unfiltered: false,
            search: String::new(),
            backwards: false,
            preview: wish.preview,
            moved: 0,
            format: wish.format,
            keys: wish.keys,
            all_grouped: wish.all_grouped,
            template: wish.template,
            state: wish.state,
            home,
            zoomed,
        };
        self.fill(&mut choose);
        self.show_selected(id, &mut choose);
        if let Some(pane) = self.panes.get_mut(&id) {
            pane.modes.push(Mode::Choose(Box::new(choose)));
        }
        self.mode_changed(id);
        Ok(())
    }

    /// Bring the lists of a window up to date, before it is drawn.
    pub fn refresh_choosers(&mut self, window: u32) {
        let panes = self
            .windows
            .get(&window)
            .map(|window| window.panes.clone())
            .unwrap_or_default();
        for pane in panes {
            self.with_choose(pane, |_, _| {});
        }
    }

    /// Change the list in a pane, and lay it out again.
    fn with_choose(&mut self, id: u32, change: impl FnOnce(&mut Self, &mut Choose)) {
        let Some(pane) = self
            .panes
            .get_mut(&id)
            .filter(|pane| matches!(pane.mode(), Some(Mode::Choose(_))))
        else {
            return;
        };
        let Some(Mode::Choose(mut choose)) = pane.modes.pop() else {
            return;
        };
        change(self, &mut choose);
        self.fill(&mut choose);
        self.show_selected(id, &mut choose);
        if let Some(pane) = self.panes.get_mut(&id) {
            pane.modes.push(Mode::Choose(choose));
        }
    }

    fn show_selected(&self, id: u32, choose: &mut Choose) {
        let Some((_, h)) = self.panes.get(&id).map(Pane::size) else {
            return;
        };
        let rows = list_rows(choose.what, choose.lines.len(), h, choose.preview);
        let at = choose.at();
        choose.top = choose
            .top
            .clamp((at + 1).saturating_sub(rows), at)
            .min(choose.lines.len().saturating_sub(rows));
    }

    /// Read what there is to choose from.
    fn fill(&self, choose: &mut Choose) {
        choose.unfiltered = false;
        choose.nodes = self.nodes(choose, true);
        if choose.nodes.is_empty() && !choose.filter.is_empty() {
            choose.unfiltered = true;
            choose.nodes = self.nodes(choose, false);
        }
        choose.flatten();
        let mut there = Vec::new();
        for node in &choose.nodes {
            node.walk(&mut there);
        }
        choose
            .tagged
            .retain(|thing| there.iter().any(|node| node.thing == *thing));
    }

    fn nodes(&self, choose: &Choose, filtered: bool) -> Vec<Node> {
        let base = self.context(&choose.state, choose.home);
        let fits = |context: &Context| {
            !filtered || choose.filter.is_empty() || is_true(&self.expand(context, &choose.filter))
        };
        let sort = choose.what.sorts()[choose.sort];
        let mut all: Vec<Node> = match choose.what {
            What::Buffers => {
                let mut all: Vec<_> = self.buffers.iter().collect();
                match sort {
                    "name" => all.sort_by(|a, b| a.name.cmp(&b.name)),
                    "size" => all.sort_by_key(|buffer| buffer.data.len()),
                    _ => all.sort_by_key(|buffer| std::cmp::Reverse(buffer.order)),
                }
                all.into_iter()
                    .filter_map(|buffer| {
                        let context = self.buffer_context(&base, buffer);
                        fits(&context).then(|| Node {
                            thing: Thing::Buffer(buffer.name.clone()),
                            name: buffer.name.clone(),
                            text: Some(self.expand(&context, &choose.format)),
                            inside: Vec::new(),
                        })
                    })
                    .collect()
            }
            What::Clients => {
                let mut all: Vec<_> = self
                    .clients
                    .values()
                    .filter(|client| client.session.is_some())
                    .collect();
                match sort {
                    "size" => all.sort_by_key(|client| (client.width, client.height)),
                    "creation" => all.sort_by_key(|client| client.id),
                    "activity" => all.sort_by_key(|client| std::cmp::Reverse(client.used)),
                    _ => all.sort_by(|a, b| a.name.cmp(&b.name)),
                }
                all.into_iter()
                    .filter_map(|client| {
                        let context = Context {
                            client: Some(client.id),
                            target: client
                                .session
                                .map(|id| self.target_of(id))
                                .unwrap_or_default(),
                            ..base.clone()
                        };
                        fits(&context).then(|| Node {
                            thing: Thing::Client(client.id),
                            name: client.name.clone(),
                            text: Some(self.expand(&context, &choose.format)),
                            inside: Vec::new(),
                        })
                    })
                    .collect()
            }
            What::Tree => return self.tree(choose, &base, &fits, sort),
            What::Custom => return self.custom_nodes(choose, &base, filtered),
        };
        if choose.reversed {
            all.reverse();
        }
        all
    }

    fn tree(
        &self,
        choose: &Choose,
        base: &Context,
        fits: &dyn Fn(&Context) -> bool,
        sort: &str,
    ) -> Vec<Node> {
        let mut sessions: Vec<_> = self
            .sessions
            .values()
            .filter(|session| {
                // One of a group stands for all, unless they are asked for.
                choose.all_grouped
                    || session.group.is_none()
                    || self.group_of(session.id).iter().min() == Some(&session.id)
            })
            .collect();
        match sort {
            "name" => sessions.sort_by(|a, b| a.name.cmp(&b.name)),
            "time" => sessions.sort_by_key(|session| std::cmp::Reverse(session.used)),
            _ => {}
        }
        if choose.reversed {
            sessions.reverse();
        }
        let mut out = Vec::new();
        for session in sessions {
            let mut windows: Vec<_> = session
                .windows
                .iter()
                .filter_map(|(&index, link)| Some((index, self.windows.get(&link.window)?)))
                .collect();
            match sort {
                "name" => windows.sort_by(|a, b| a.1.name.cmp(&b.1.name)),
                "time" => windows.sort_by_key(|(_, window)| std::cmp::Reverse(window.activity)),
                _ => {}
            }
            if choose.reversed {
                windows.reverse();
            }
            let mut inside = Vec::new();
            for (index, window) in windows {
                let target = Target {
                    session: Some(session.id),
                    index: Some(index),
                    window: Some(window.id),
                    pane: Some(window.active),
                };
                let mut panes: Vec<u32> = window.panes.clone();
                if choose.reversed {
                    panes.reverse();
                }
                let mut inner = Vec::new();
                for pane in panes {
                    let context = Context {
                        target: Target {
                            pane: Some(pane),
                            ..target
                        },
                        kind: 3,
                        ..base.clone()
                    };
                    if !fits(&context) {
                        continue;
                    }
                    inner.push(Node {
                        thing: Thing::Pane(session.id, index, pane),
                        name: self.pane_number(pane).to_string(),
                        text: Some(self.expand(&context, &choose.format)),
                        inside: Vec::new(),
                    });
                }
                if inner.is_empty() {
                    continue;
                }
                // A window with one pane is that pane.
                if window.panes.len() == 1 {
                    inner.clear();
                }
                let context = Context {
                    target,
                    kind: 2,
                    ..base.clone()
                };
                inside.push(Node {
                    thing: Thing::Window(session.id, index),
                    name: index.to_string(),
                    text: Some(self.expand(&context, &choose.format)),
                    inside: inner,
                });
            }
            if inside.is_empty() {
                continue;
            }
            let context = Context {
                target: self.target_of(session.id),
                kind: 1,
                ..base.clone()
            };
            out.push(Node {
                thing: Thing::Session(session.id),
                name: session.name.clone(),
                text: Some(self.expand(&context, &choose.format)),
                inside,
            });
        }
        out
    }

    /// How a command names a thing.
    /// The name of a thing, as a value for the text of a command.
    fn target_text(&self, thing: &Thing) -> String {
        let session = |id: &u32| {
            self.sessions
                .get(id)
                .map(|session| session.name.clone())
                .unwrap_or_default()
        };
        text::as_value(&match thing {
            Thing::Session(id) => format!("={}:", session(id)),
            Thing::Window(id, index) => format!("={}:{index}.", session(id)),
            Thing::Pane(id, index, pane) => format!("={}:{index}.%{pane}", session(id)),
            Thing::Buffer(name) => name.clone(),
            Thing::Client(id) => self
                .clients
                .get(id)
                .map(|client| client.name.clone())
                .unwrap_or_default(),
            Thing::Group(_) | Thing::Setting(..) | Thing::Table(_) | Thing::Key(..) => {
                String::new()
            }
        })
    }

    /// A key in the list of a pane.
    pub fn choose_key(&mut self, client: u32, id: u32, key: Key, mouse: Option<Event>) {
        self.redraw_pane(id);
        let Some(Mode::Choose(choose)) = self.panes.get(&id).and_then(Pane::mode) else {
            return;
        };
        let context = self.context(&choose.state, choose.home);
        let (_, h) = self.panes[&id].size();
        let rows = list_rows(choose.what, choose.lines.len(), h, choose.preview);
        let what = choose.what;
        if let Some(event) = mouse {
            let Some((_, y)) = self.panes.get(&id).and_then(|pane| event.in_pane(pane)) else {
                return;
            };
            let line = choose.top + y;
            let Base::Mouse(act, button, _) = key.base else {
                return;
            };
            use crate::keys::Act;
            match (act, button) {
                (Act::WheelUp, _) => self.with_choose(id, |_, choose| choose.go(-1, false)),
                (Act::WheelDown, _) => self.with_choose(id, |_, choose| choose.go(1, false)),
                (Act::Down | Act::DoubleClick, 1) if y < rows && line < choose.lines.len() => {
                    self.with_choose(id, |_, choose| {
                        choose.selected = choose.lines.get(line).map(|(thing, _)| thing.clone())
                    });
                    if act == Act::DoubleClick {
                        self.chosen(client, id);
                    }
                }
                _ => {}
            }
            return;
        }
        let shortcut = (0..choose.lines.len())
            .find(|&line| Key::parse(&choose.key_name(self, &context, line)) == Some(key));
        if let Some(line) = shortcut {
            self.with_choose(id, |_, choose| {
                choose.selected = choose.lines.get(line).map(|(thing, _)| thing.clone())
            });
            return self.chosen(client, id);
        }
        let Key { mods, base } = key;
        let tree = what == What::Tree;
        let nests = tree || what == What::Custom;
        match (mods, base) {
            (0, Base::Char(way @ ('s' | 'S' | 'w'))) if what == What::Custom => {
                self.change_custom(client, id, way)
            }
            (0, Base::Char(way @ ('d' | 'D' | 'u' | 'U'))) if what == What::Custom => self
                .drop_custom(
                    client,
                    id,
                    way.eq_ignore_ascii_case(&'d'),
                    way.is_ascii_uppercase(),
                ),
            (0, Base::Char('O' | 'r')) if what == What::Custom => {}
            (0, Base::Char('q' | '\x1b')) | (CTRL, Base::Char('g')) => self.leave_mode(id),
            (0, Base::Char('\r')) => self.chosen(client, id),
            (0, Base::Up | Base::Char('k')) | (CTRL, Base::Char('p')) => {
                self.with_choose(id, |_, choose| choose.go(-1, true))
            }
            (0, Base::Down | Base::Char('j')) | (CTRL, Base::Char('n')) => {
                self.with_choose(id, |_, choose| choose.go(1, true))
            }
            (0, Base::PPage) | (CTRL, Base::Char('b')) => {
                self.with_choose(id, |_, choose| choose.go(-(rows as isize), false))
            }
            (0, Base::NPage) | (CTRL, Base::Char('f')) => {
                self.with_choose(id, |_, choose| choose.go(rows as isize, false))
            }
            (0, Base::Home | Base::Char('g')) => {
                self.with_choose(id, |_, choose| choose.go(-(1 << 30), false))
            }
            (0, Base::End | Base::Char('G')) => {
                self.with_choose(id, |_, choose| choose.go(1 << 30, false))
            }
            (0, Base::Left | Base::Char('h' | '-')) if !nests => {
                self.with_choose(id, |_, choose| choose.go(-1, false))
            }
            (0, Base::Right | Base::Char('l' | '+')) if !nests => {
                self.with_choose(id, |_, choose| choose.go(1, false))
            }
            (0, Base::Left | Base::Char('h' | '-')) => self.with_choose(id, |_, choose| {
                let Some(thing) = choose.selected.clone() else {
                    return;
                };
                if choose.open.contains(&thing)
                    && choose
                        .node(&thing)
                        .is_some_and(|node| !node.inside.is_empty())
                {
                    choose.open.remove(&thing);
                } else if let Some(parent) = parents(&thing).into_iter().next() {
                    choose.open.remove(&parent);
                    choose.selected = Some(parent);
                }
            }),
            (0, Base::Right | Base::Char('l' | '+')) => self.with_choose(id, |_, choose| {
                let Some(thing) = choose.selected.clone() else {
                    return;
                };
                if choose
                    .node(&thing)
                    .is_some_and(|node| !node.inside.is_empty())
                    && !choose.open.contains(&thing)
                {
                    choose.open.insert(thing);
                } else {
                    choose.go(1, false);
                }
            }),
            (META, Base::Char('+')) if nests => self.with_choose(id, |_, choose| {
                let all: Vec<Thing> = choose.nodes.iter().map(|node| node.thing.clone()).collect();
                choose.open.extend(all);
            }),
            (META, Base::Char('-')) if nests => self.with_choose(id, |_, choose| {
                choose.open.retain(|thing| {
                    !matches!(thing, Thing::Session(_) | Thing::Group(_) | Thing::Table(_))
                })
            }),
            (0, Base::Char('H')) if tree => self.with_choose(id, |_, choose| {
                let Target {
                    session: Some(session),
                    index: Some(index),
                    pane: Some(pane),
                    ..
                } = choose.home
                else {
                    return;
                };
                let several = choose
                    .node(&Thing::Window(session, index))
                    .is_some_and(|node| !node.inside.is_empty());
                choose.open.insert(Thing::Session(session));
                if several {
                    choose.open.insert(Thing::Window(session, index));
                }
                choose.selected = Some(if several {
                    Thing::Pane(session, index, pane)
                } else {
                    Thing::Window(session, index)
                });
            }),
            (0, Base::Char('H')) if what == What::Custom => {
                self.with_choose(id, |_, choose| choose.hides = !choose.hides)
            }
            (0, Base::Char(way @ ('<' | '>'))) if tree => self.with_choose(id, |server, choose| {
                server.move_previews(id, choose, if way == '>' { 1 } else { -1 })
            }),
            (0, Base::Char('m')) if tree => {
                let Some(target) = self.selected_target(id) else {
                    return;
                };
                self.set_mark(Some(target));
            }
            (0, Base::Char('M')) if tree => self.set_mark(None),
            (0, Base::Char('t')) => self.with_choose(id, |_, choose| {
                let Some(thing) = choose.selected.clone() else {
                    return;
                };
                if !choose.tagged.remove(&thing) {
                    choose.tagged.insert(thing);
                }
                choose.go(1, false);
            }),
            (0, Base::Char('T')) => self.with_choose(id, |_, choose| choose.tagged.clear()),
            (CTRL, Base::Char('t')) => self.with_choose(id, |_, choose| {
                // In a tree the windows, or what has none, and nothing above them.
                let mut all = Vec::new();
                for node in &choose.nodes {
                    all.extend(
                        if choose.what == What::Custom && !choose.open.contains(&node.thing) {
                            Vec::new()
                        } else if nests {
                            node.inside.iter().map(|node| node.thing.clone()).collect()
                        } else {
                            vec![node.thing.clone()]
                        },
                    );
                }
                choose.tagged = all.into_iter().collect();
            }),
            (0, Base::Char('O')) => self.with_choose(id, |_, choose| {
                choose.sort = (choose.sort + 1) % choose.what.sorts().len()
            }),
            (0, Base::Char('r')) => {
                self.with_choose(id, |_, choose| choose.reversed = !choose.reversed)
            }
            (0, Base::Char('v')) => self.with_choose(id, |_, choose| {
                choose.preview = !choose.preview;
                if choose.preview {
                    choose.top = 0;
                }
            }),
            (CTRL, Base::Char('s')) | (0, Base::Char('/' | '?')) => {
                self.ask_about(client, id, Ask::Search, "(search) ", String::new(), false)
            }

            (0, Base::Char(way @ ('n' | 'N'))) => {
                self.with_choose(id, |_, choose| choose.backwards = way == 'N');
                self.search_list(id);
            }
            (0, Base::Char('f')) => {
                let filter = choose.filter.clone();
                self.ask_about(client, id, Ask::Filter, "(filter) ", filter, false);
            }
            (0, Base::Char(':')) if tree => {
                let ask = if choose.tagged.is_empty() {
                    "(current) ".to_owned()
                } else {
                    format!("({} tagged) ", choose.tagged.len())
                };
                self.ask_about(client, id, Ask::Command, &ask, String::new(), false);
            }
            (0, Base::Char('x')) if tree => {
                let Some(node) = choose
                    .selected
                    .as_ref()
                    .and_then(|thing| choose.node(thing))
                else {
                    return;
                };
                let kind = match node.thing {
                    Thing::Session(_) => "session",
                    Thing::Window(..) => "window",
                    _ => "pane",
                };
                let ask = format!("Kill {kind} {}? ", node.name);
                self.ask_about(client, id, Ask::Kill, &ask, String::new(), true);
            }
            (0, Base::Char('X')) if tree => {
                if choose.tagged.is_empty() {
                    return;
                }
                let ask = format!("Kill {} tagged? ", choose.tagged.len());
                self.ask_about(client, id, Ask::KillTagged, &ask, String::new(), true);
            }
            (0, Base::Char('e')) if what == What::Buffers => {
                if let Some(Thing::Buffer(name)) = choose.selected.clone() {
                    self.edit_buffer(client, &name);
                }
            }
            (0, Base::Char(way @ ('p' | 'P'))) if what == What::Buffers => {
                let all = choose.meant(way == 'P');
                let (template, state) = (choose.template.clone(), choose.state.clone());
                self.leave_mode(id);
                for thing in all {
                    let name = self.target_text(&thing);
                    self.give(client, with_state(&template, &state), vec![name]);
                }
            }
            (0, Base::Char(way @ ('d' | 'D'))) if what == What::Buffers => {
                for thing in choose.meant(way == 'D') {
                    if let Thing::Buffer(name) = thing {
                        self.remove_buffer(&name);
                    }
                }
                if self.buffers.is_empty() {
                    return self.leave_mode(id);
                }
                self.after_removal(id);
            }
            (0, Base::Char(way @ ('d' | 'D' | 'x' | 'X' | 'z' | 'Z'))) if what == What::Clients => {
                for thing in choose.meant(way.is_ascii_uppercase()) {
                    let Thing::Client(other) = thing else {
                        continue;
                    };
                    match way.to_ascii_lowercase() {
                        'z' => self.suspend(other),
                        way => self.detach(other, way == 'x'),
                    }
                }
                self.after_removal(id);
            }
            _ => {}
        }
    }

    /// What is below the selected thing comes in its place when that goes.
    fn after_removal(&mut self, id: u32) {
        let Some(Mode::Choose(choose)) = self.panes.get(&id).and_then(Pane::mode) else {
            return;
        };
        let at = choose.at();
        self.with_choose(id, |server, choose| {
            server.fill(choose);
            choose.selected = choose
                .lines
                .get(at.min(choose.lines.len().saturating_sub(1)))
                .map(|(thing, _)| thing.clone());
        });
        self.redraw_pane(id);
    }

    fn move_previews(&self, id: u32, choose: &mut Choose, by: isize) {
        let Some((w, _)) = self.panes.get(&id).map(Pane::size) else {
            return;
        };
        let (count, now) = match &choose.selected {
            Some(Thing::Session(session)) => {
                let Some(session) = self.sessions.get(session) else {
                    return;
                };
                (
                    session.windows.len(),
                    session
                        .windows
                        .keys()
                        .position(|&index| index == session.current)
                        .unwrap_or(0),
                )
            }
            Some(Thing::Window(session, index)) => {
                let window = self
                    .sessions
                    .get(session)
                    .and_then(|session| session.windows.get(index))
                    .and_then(|link| self.windows.get(&link.window));
                let Some(window) = window else { return };
                (
                    window.panes.len(),
                    window
                        .panes
                        .iter()
                        .position(|&pane| pane == window.active)
                        .unwrap_or(0),
                )
            }
            _ => return,
        };
        let shown = (w.saturating_sub(4) / NARROW).clamp(1, count.max(1));
        let most = count - shown;
        let start = if now < shown {
            0
        } else if now >= most {
            most
        } else {
            now - shown / 2
        } as isize;
        choose.moved = (start + choose.moved + by).clamp(0, most as isize) - start;
    }

    fn selected_target(&self, id: u32) -> Option<Target> {
        let Some(Mode::Choose(choose)) = self.panes.get(&id)?.mode() else {
            return None;
        };
        let (session, index, pane) = match choose.selected.as_ref()? {
            Thing::Session(session) => (*session, self.sessions.get(session)?.current, None),
            Thing::Window(session, index) => (*session, *index, None),
            Thing::Pane(session, index, pane) => (*session, *index, Some(*pane)),
            _ => return None,
        };
        let window = self.sessions.get(&session)?.windows.get(&index)?.window;
        Some(Target {
            session: Some(session),
            index: Some(index),
            window: Some(window),
            pane: pane.or(Some(self.windows.get(&window)?.active)),
        })
    }

    fn chosen(&mut self, client: u32, id: u32) {
        let Some(Mode::Choose(choose)) = self.panes.get(&id).and_then(Pane::mode) else {
            return;
        };
        let Some(thing) = choose.selected.clone() else {
            return;
        };
        if choose.what == What::Custom {
            return self.change_custom(client, id, 's');
        }
        let (template, state) = (choose.template.clone(), choose.state.clone());
        let name = self.target_text(&thing);
        self.leave_mode(id);
        self.give(client, with_state(&template, &state), vec![name]);
    }

    fn ask_about(&mut self, client: u32, id: u32, ask: Ask, words: &str, first: String, one: bool) {
        let kind = if matches!(ask, Ask::Search | Ask::Filter) {
            Kind::Search
        } else {
            Kind::Command
        };
        self.ask(
            client,
            Prompt::new(
                kind,
                Flags {
                    one,
                    ..Flags::default()
                },
                For::Choose(id, ask),
                None,
                vec![(words.to_owned(), first)],
            ),
        );
    }

    /// The answer to a question about the list of a pane.
    pub fn choose_answered(&mut self, client: u32, id: u32, ask: Ask, answer: &str) {
        self.redraw_pane(id);
        let Some(Mode::Choose(choose)) = self.panes.get(&id).and_then(Pane::mode) else {
            return;
        };
        match ask {
            Ask::Set(..) | Ask::Drop(..) => self.custom_answered(client, id, ask, answer),
            Ask::Search => {
                let answer = answer.to_owned();
                self.with_choose(id, |_, choose| choose.search = answer);
                self.search_list(id);
            }
            Ask::Filter => {
                let answer = answer.to_owned();
                self.with_choose(id, |_, choose| choose.filter = answer);
            }
            Ask::Command => {
                if answer.is_empty() {
                    return;
                }
                let state = choose.state.clone();
                let all = if choose.tagged.is_empty() {
                    choose.meant(false)
                } else {
                    choose.meant(true)
                };
                for thing in all {
                    let name = self.target_text(&thing);
                    self.run_template(answer, &[name], self.state_for(client, state.clone()));
                }
            }
            Ask::Kill | Ask::KillTagged => {
                if !matches!(answer, "y" | "Y") {
                    return;
                }
                for thing in choose.meant(ask == Ask::KillTagged) {
                    match thing {
                        Thing::Session(id) => self.kill_session(id),
                        Thing::Window(session, index) => {
                            let window = self
                                .sessions
                                .get(&session)
                                .and_then(|session| session.windows.get(&index))
                                .map(|link| link.window);
                            if let Some(window) = window {
                                self.kill_window(window);
                            }
                        }
                        Thing::Pane(.., pane) => self.remove_pane(pane),
                        _ => {}
                    }
                }
                self.after_removal(id);
            }
        }
    }

    /// Go to the next or the last thing whose name has the text.
    fn search_list(&mut self, id: u32) {
        self.with_choose(id, |server, choose| {
            choose.top = 0;
            if choose.search.is_empty() { return; }
            let mut all = Vec::new();
            for node in &choose.nodes { node.walk(&mut all); }
            let now = all.iter().position(|node| Some(&node.thing) == choose.selected.as_ref()).unwrap_or(0);
            let has = |node: &&&Node| {
                let in_text = matches!(&node.thing, Thing::Buffer(name) if server.buffers.iter().any(|buffer| buffer.name == *name && text::from_bytes(&buffer.data).contains(&choose.search)));
                let name = match &node.thing {
                    Thing::Window(session, index) => server.sessions.get(session).and_then(|session| session.windows.get(index)).and_then(|link| server.windows.get(&link.window)).map(|window| window.name.clone()),
                    Thing::Pane(.., pane) => server.current_command(*pane),
                    _ => Some(node.name.clone()),
                };
                in_text || name.is_some_and(|name| name.contains(&choose.search))
            };
            let after = all[now + 1..].iter().chain(&all[..=now]);
            let found = if !choose.backwards { after.clone().find(has) } else { all[now..].iter().chain(&all[..now]).rev().find(has) };
            let Some(thing) = found.map(|node| node.thing.clone()) else { return };
            choose.open.extend(parents(&thing));
            choose.selected = Some(thing);
        });
        self.redraw_pane(id);
    }
}

/// The purpose of a choice with the state of the command that asked for it.
fn with_state(template: &For, state: &State) -> For {
    match template {
        For::Template(list, text, _) => For::Template(list.clone(), text.clone(), state.clone()),
        other => other.clone(),
    }
}
