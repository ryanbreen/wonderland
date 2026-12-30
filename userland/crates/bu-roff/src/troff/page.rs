//! Pages, diversions, and the traps that run macros at positions on them
//! (groff(7), "Traps" and "Diversions").
use super::{
    input::{Item, Kind, Text},
    layout::{width, Partial, Style},
    tty::{joined, Cell, DOWN, LEFT, RIGHT, UP},
    Fault, Node, Troff, HORIZONTAL, VERTICAL,
};
use std::{collections::BTreeMap, rc::Rc};

/// The page itself, below every diversion.
#[derive(Debug, Default)]
pub(crate) struct Top {
    pub started: bool,
    /// The baseline of the last line, down from the top of the page.
    pub position: i64,
    /// The lowest position reached.
    pub high: i64,
    pub length: i64,
    pub offset: i64,
    /// `.ns`: ignore `.sp` until there is text.
    pub no_space: bool,
    pub ejecting: bool,
    /// Positions as `.wh` was given them, which count from the bottom when
    /// negative, and macro names.
    pub traps: Vec<(i64, String)>,
    /// How far the last trap cut a space short, and what `.ne` needed there.
    pub truncated: i64,
    pub needed: i64,
    pub cells: Vec<Cell>,
    /// The arms of the lines that `\D` drew, by row and column.
    pub lines: BTreeMap<(i64, i64), u8>,
}

#[derive(Debug)]
pub(crate) struct Diversion {
    pub name: String,
    /// What `.da` appends to.
    pub items: Vec<Item>,
    pub position: i64,
    pub width: i64,
    pub trap: Option<(i64, String)>,
    /// `.box`: the partial line outside, which stays there.
    pub outside: Option<Partial>,
    pub mark: i64,
    /// `.ns` outside, which holds again at the end.
    pub no_space: bool,
}

/// The row of a position. One halfway between two rows belongs to the lower one.
fn row_of(v: i64) -> i64 {
    (v + VERTICAL / 2).div_euclid(VERTICAL)
}

fn column_of(h: i64) -> i64 {
    (h + HORIZONTAL / 2).div_euclid(HORIZONTAL).max(0)
}

/// How many traps may run inside one another.
const NESTED: usize = 100;

impl Troff<'_> {
    /// The position on the page or in the current diversion.
    pub(crate) fn position_now(&self) -> i64 {
        self.diversions
            .last()
            .map_or(self.top.position, |d| d.position)
    }

    /// Where a page trap stands, counting from the top.
    fn place_of(&self, at: i64) -> i64 {
        if at < 0 {
            self.top.length + at
        } else {
            at
        }
    }

    /// The first trap below the current position.
    pub(crate) fn next_trap(&self) -> Option<(i64, String)> {
        if self.trapless {
            return None;
        }
        self.top
            .traps
            .iter()
            .map(|(at, name)| (self.place_of(*at), name))
            .filter(|(at, _)| *at > self.top.position && *at < self.top.length)
            .min_by_key(|(at, _)| *at)
            .map(|(at, name)| (at, name.clone()))
    }

    /// The distance to the next trap or the end of the page.
    pub(crate) fn to_trap(&self) -> i64 {
        if let Some(d) = self.diversions.last() {
            return match &d.trap {
                Some((at, _)) if *at > d.position => at - d.position,
                _ => i64::from(i32::MAX),
            };
        }
        self.next_trap().map_or(self.top.length, |(at, _)| at) - self.top.position
    }

    /// Run a macro now, in the middle of whatever caused it.
    pub(crate) fn spring(&mut self, name: &str) {
        if let Some(later) = &mut self.deferred {
            later.push(name.to_owned());
            return;
        }
        if self.nested == NESTED {
            self.say("fatal error: input stack limit exceeded (probable infinite loop)");
            self.fault = Some(Fault::Failed);
            return;
        }
        let call: Vec<Item> = super::input::text(&format!("{}{name}\n", self.env.control));
        let hold = std::mem::take(&mut self.hold);
        let floor = std::mem::replace(&mut self.floor, self.frames.len());
        let tok = self.tok.clone();
        self.nested += 1;
        self.push(call.into(), Kind::Text, "", None);
        self.run();
        self.nested -= 1;
        self.tok = tok;
        self.hold = hold;
        self.floor = floor;
    }

    /// Begin the first page, once something needs one.
    pub(crate) fn start_page(&mut self) {
        if self.top.started || !self.diversions.is_empty() {
            return;
        }
        self.top.started = true;
        self.top.position = 0;
        if self.for_driver() {
            self.begin_output();
        }
        self.top_of_page();
    }

    fn top_of_page(&mut self) {
        let trap = self.top.traps.iter().find(|(at, _)| *at == 0);
        if let Some(name) = trap.map(|(_, name)| name.clone()) {
            self.spring(&name);
        }
    }

    fn new_page(&mut self) {
        self.flush_page();
        self.top.position = 0;
        self.top.high = 0;
        self.top.ejecting = false;
        self.pages += 1;
        self.page_number = self.next_page.take().unwrap_or(self.page_number + 1);
        if self.done {
            self.top.started = false;
            return;
        }
        if self.for_driver() {
            self.begin_output();
        }
        self.top_of_page();
    }

    /// Go to the next page, by way of the traps in between.
    pub(crate) fn eject(&mut self) {
        self.top.ejecting = true;
        let page = self.pages;
        while self.fault.is_none() {
            let Some((at, name)) = self.next_trap() else {
                self.new_page();
                return;
            };
            self.top.position = at;
            self.spring(&name);
            if self.pages != page {
                return;
            }
        }
    }

    /// Move down, but no further than the next trap, and run that.
    pub(crate) fn space(&mut self, distance: i64) {
        if let Some(d) = self.diversions.last_mut() {
            d.items.push(Item::Vertical(distance));
            self.advance_diversion(distance);
            return;
        }
        self.start_page();
        if distance < 0 {
            self.top.position = (self.top.position + distance).max(0);
            return;
        }
        self.descend(distance);
    }

    fn descend(&mut self, distance: i64) {
        let target = self.top.position + distance;
        match self.next_trap().filter(|(at, _)| *at <= target) {
            Some((at, name)) => {
                self.top.position = at;
                self.top.truncated = target - at;
                self.spring(&name);
            }
            None => {
                self.top.position = target;
                self.top.high = self.top.high.max(target);
                if target >= self.top.length {
                    self.new_page();
                }
            }
        }
    }

    fn advance_diversion(&mut self, distance: i64) {
        let Some(d) = self.diversions.last_mut() else {
            return;
        };
        let old = d.position;
        d.position = (old + distance).max(0);
        let new = d.position;
        if let Some((_, name)) = d
            .trap
            .clone()
            .filter(|(at, _)| (old + 1..=new).contains(at))
        {
            self.spring(&name);
        }
    }

    /// Put a finished line on the page or in the diversion.
    pub(crate) fn output(&mut self, nodes: Vec<Node>) {
        let extra = |above: bool| {
            nodes
                .iter()
                .filter_map(|n| match n {
                    Node::Extra(e) if (*e < 0) == above => Some(e.abs()),
                    _ => None,
                })
                .max()
                .unwrap_or(0)
        };
        let (above, below) = (extra(true), extra(false));
        let spacing = self.env.spacing;
        let extra = below;
        let below = below + self.env.after + (self.env.line_spacing - 1).max(0) * spacing;
        if let Some(d) = self.diversions.last_mut() {
            self.top.no_space = false;
            d.width = d.width.max(width(&nodes));
            d.items
                .extend(nodes.into_iter().map(|n| Item::Node(Rc::new(n))));
            d.items.push(Item::Char('\n'));
            self.advance_diversion(above + spacing + below);
            return;
        }
        self.start_page();
        self.top.no_space = false;
        let trap = self.next_trap();
        self.top.position += above + spacing;
        self.top.high = self.top.high.max(self.top.position);
        let (h, v) = (self.top.offset, self.top.position);
        if self.settings.approximate {
            self.approximate_line(&nodes);
        } else if self.settings.intermediate {
            self.write_line(&nodes, h, v, above + spacing, extra);
        } else {
            self.place(&nodes, h, v);
        }
        match trap.filter(|(at, _)| *at <= self.top.position) {
            Some((_, name)) => self.spring(&name),
            None if self.top.position >= self.top.length => self.new_page(),
            None if below > 0 => self.descend(below),
            None => (),
        }
    }

    /// Put characters on the grid. Returns where the next one would go.
    fn place(&mut self, nodes: &[Node], mut h: i64, mut v: i64) -> (i64, i64) {
        for node in nodes {
            match node {
                Node::Glyph(g) => self.cell(h, v, g.text.clone(), g.style, false),
                Node::Space {
                    width,
                    style: Some(style),
                    ..
                } => {
                    for i in 0..width / HORIZONTAL {
                        self.cell(h + i * HORIZONTAL, v, " ".into(), *style, false);
                    }
                }
                Node::Raise(n) => v -= n,
                Node::Draw(across, down) => {
                    self.draw_line((h, v), (h + across, v + down));
                    v += down;
                }
                Node::Over(parts, width) => {
                    for part in parts {
                        let at = h + super::quantum((width - part.width()) / 2, HORIZONTAL);
                        self.place(std::slice::from_ref(part), at, v);
                    }
                }
                Node::Pile(parts) => {
                    let mut y = v - parts.len() as i64 / 2 * VERTICAL;
                    for part in parts {
                        self.place(std::slice::from_ref(part), h, y);
                        y += VERTICAL;
                    }
                }
                Node::Zero(parts) => {
                    self.place(parts, h, v);
                }
                Node::Group(parts) => {
                    (_, v) = self.place(parts, h, v);
                }
                Node::Link(target) => {
                    // A control character would end the address early.
                    let target = target.replace(char::is_control, "");
                    let text = format!("\x1b]8;;{target}\x1b\\");
                    self.cell(h, v, text.into(), Style::default(), true);
                }
                _ => (),
            }
            h += node.width();
        }
        (h, v)
    }

    /// Draw a line across or down, both ends included. A terminal has no others.
    fn draw_line(&mut self, from: (i64, i64), to: (i64, i64)) {
        if from.0 != to.0 && from.1 != to.1 {
            return;
        }
        let place = |(h, v): (i64, i64)| (row_of(v), column_of(h));
        let ((top, left), (bottom, right)) = (
            place((from.0.min(to.0), from.1.min(to.1))),
            place((from.0.max(to.0), from.1.max(to.1))),
        );
        if top < 1 {
            self.say("error: output above first line discarded");
        }
        // What is above the page does not print. A line is no longer than the text that a
        // page can hold.
        let last = top.max(1).saturating_add(super::tty::COLUMNS);
        for row in top.max(1)..=bottom.min(last) {
            for column in left..=right.min(super::tty::COLUMNS - 1) {
                let mut arms = 0;
                for (there, arm) in [
                    (row > top, UP),
                    (row < bottom, DOWN),
                    (column > left, LEFT),
                    (column < right, RIGHT),
                ] {
                    arms |= if there { arm } else { 0 };
                }
                *self.top.lines.entry((row, column)).or_default() |= arms;
            }
        }
    }

    fn cell(&mut self, h: i64, v: i64, text: Rc<str>, mut style: Style, link: bool) {
        if !self.colors {
            style.color = None;
            style.fill = None;
        }
        let row = row_of(v);
        if row < 1 {
            self.say("error: output above first line discarded");
            return;
        }
        let column = column_of(h);
        if column >= super::tty::COLUMNS {
            self.say("error: character with ridiculous horizontal position discarded");
            return;
        }
        self.top.cells.push(Cell {
            row,
            column,
            text,
            style,
            link,
        });
    }

    /// Print the page so far.
    pub(crate) fn flush_page(&mut self) {
        if self.for_driver() {
            if !self.done && !self.settings.approximate {
                self.finish_output();
            }
            return;
        }
        // Lines come before the text over them.
        let device = self.settings.device;
        let mut cells: Vec<Cell> = std::mem::take(&mut self.top.lines)
            .into_iter()
            .map(|((row, column), arms)| Cell {
                row,
                column,
                text: joined(arms, device).to_string().into(),
                style: Style::default(),
                link: false,
            })
            .collect();
        cells.append(&mut self.top.cells);
        let wanted = self.settings.pages.is_empty()
            || self
                .settings
                .pages
                .iter()
                .any(|(from, to)| (*from..=*to).contains(&self.page_number));
        if wanted {
            cells.sort_by_key(|c| (c.row, c.column));
            // A page keeps the text below its end, as when `.pl` made it shorter.
            let last = cells.last().map_or(0, |c| c.row);
            let rows = last.max(self.top.length / VERTICAL);
            let rows = rows.min(i64::from(i32::MAX) / VERTICAL);
            super::tty::render(&cells, rows, self.settings, &mut self.out);
        }
    }

    /// Place a three-part title as `.tl` does.
    pub(crate) fn title(&mut self, left: Vec<Node>, center: Vec<Node>, right: Vec<Node>) {
        let length = self.env.title_length;
        let mut nodes = left;
        let hor = self.dev.hor;
        let start = (length - width(&center) + hor) / 2 / hor * hor;
        nodes.push(Node::Motion(start - width(&nodes)));
        nodes.extend(center);
        nodes.push(Node::Motion(length - width(&nodes) - width(&right)));
        nodes.extend(right);
        self.output(nodes);
    }

    pub(crate) fn define(&mut self, name: &str, value: Vec<Item>) {
        let value: Text = value.into();
        match self.names.get(name) {
            Some(&super::Name::Object(i)) => self.objects[i] = value,
            _ => {
                self.objects.push(value);
                let index = self.objects.len() - 1;
                self.names
                    .insert(name.to_owned(), super::Name::Object(index));
            }
        }
    }

    /// End the current diversion.
    pub(crate) fn end_diversion(&mut self) {
        let Some(d) = self.diversions.pop() else {
            return;
        };
        self.top.no_space = d.no_space;
        if let Some(outside) = d.outside {
            self.env.partial = outside;
        }
        self.set_register("dn", d.position);
        self.set_register("dl", d.width);
        self.define(&d.name, d.items);
    }
}
