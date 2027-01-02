//! The status line: text with styles in it, laid out in a row.
use crate::{
    cell::{self, Align, Colour, Glyph, List, Look, Push, Range, Style},
    format::Context,
    model::{now, Place, Server},
};

/// A row with styles, and which parts of it a click finds.
#[derive(Clone, Debug, Default)]
pub struct Line {
    pub glyphs: Vec<Glyph>,
    pub ranges: Vec<(usize, usize, Range)>,
    /// The columns that have text, from the left to the right.
    pub used: Vec<(usize, usize)>,
}

impl Line {
    pub fn range(&self, x: usize) -> Option<&(usize, usize, Range)> {
        self.ranges
            .iter()
            .find(|(from, to, _)| (*from..*to).contains(&x))
    }
}

/// A part of the row: before the list, the list, or after it.
#[derive(Default)]
struct Part {
    glyphs: Vec<Glyph>,
    ranges: Vec<(usize, usize, Range)>,
}

impl Part {
    fn width(&self) -> usize {
        self.glyphs.len()
    }

    fn push(&mut self, c: char, style: &Style) {
        let from = self.glyphs.len();
        cell::push(&mut self.glyphs, c, style.look);
        if style.range == Range::None {
            return;
        }
        let to = self.glyphs.len();
        match self.ranges.last_mut() {
            Some((_, end, range)) if *end == from && *range == style.range => *end = to,
            _ => self.ranges.push((from, to, style.range.clone())),
        }
    }

    /// Put some of it in a line.
    fn put(&self, line: &mut Line, at: usize, from: usize, count: usize) {
        let to = (from + count).min(self.glyphs.len());
        for (offset, glyph) in self
            .glyphs
            .get(from..to)
            .unwrap_or_default()
            .iter()
            .enumerate()
        {
            if let Some(place) = line.glyphs.get_mut(at + offset) {
                *place = *glyph;
            }
        }
        if from < to {
            line.used.push((at, at + to - from));
        }
        for (start, end, range) in &self.ranges {
            let (start, end) = ((*start).max(from), (*end).min(to));
            if start < end {
                line.ranges
                    .push((at + start - from, at + end - from, range.clone()));
            }
        }
    }
}

/// The pieces of a text: `Ok` for a character, and `Err` for a style.
pub fn pieces(text: &str) -> Vec<Result<char, &str>> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        if c != '#' {
            out.push(Ok(c));
            rest = &rest[c.len_utf8()..];
            continue;
        }
        let marks = rest.len() - rest.trim_start_matches('#').len();
        rest = &rest[marks..];
        let style = rest.starts_with('[');
        out.extend(std::iter::repeat_n(
            Ok('#'),
            if style { marks / 2 } else { marks.div_ceil(2) },
        ));
        if !style {
            continue;
        }
        if marks % 2 == 0 {
            out.push(Ok('['));
            rest = &rest[1..];
            continue;
        }
        let Some(end) = rest.find(']') else { break };
        let change = &rest[1..end];
        out.push(Err(change));
        rest = &rest[end + 1..];
        // Then nothing more is a style.
        if change.contains("ignore") && crate::cell::style(change).ignore {
            out.extend(rest.chars().map(Ok));
            break;
        }
    }
    out
}

/// Lay out a text in so many columns.
pub fn lay_out(text: &str, base: &Look, width: usize) -> Line {
    // Left, center, right, and absolute center, each before and after the list.
    let mut parts: [Part; 8] = Default::default();
    let mut list = Part::default();
    let mut markers: [Part; 2] = Default::default();
    let mut list_align = None;
    let mut focus = None;
    let mut style = Style::of(*base);
    let mut default = *base;
    let mut fill = None;
    let place = |align: Align| match align {
        Align::Default | Align::Left => 0,
        Align::Centre => 1,
        Align::Right => 2,
        Align::Absolute => 3,
    };
    for piece in pieces(text) {
        let c = match piece {
            Ok(c) => {
                if c.is_control() {
                    continue;
                } else {
                    c
                }
            }
            Err(change) => {
                let was = style.list;
                if style.apply(change, &default).is_none() {
                    continue;
                }
                match style.push {
                    Push::Push => default = style.look,
                    Push::Pop => default = *base,
                    Push::No => {}
                }
                if style.fill.is_some() {
                    fill = style.fill;
                }
                if style.list == List::On && list_align.is_none() {
                    list_align = Some(place(style.align));
                }
                if style.list == List::Focus && was != List::Focus {
                    focus = Some((list.width(), list.width()));
                }
                continue;
            }
        };
        let to = match style.list {
            List::Off => {
                &mut parts[place(style.align)
                    + if list_align == Some(place(style.align)) {
                        4
                    } else {
                        0
                    }]
            }
            List::On | List::Focus => &mut list,
            List::LeftMarker => &mut markers[0],
            List::RightMarker => &mut markers[1],
        };
        to.push(c, &style);
        if style.list == List::Focus {
            focus = focus.map(|(from, _)| (from, list.width()));
        }
    }
    let ground = Look {
        bg: fill
            .filter(|&colour| colour != Colour::Default)
            .unwrap_or(base.bg),
        ..*base
    };
    let mut line = Line {
        glyphs: vec![Glyph::space(ground); width],
        ranges: Vec::new(),
        used: Vec::new(),
    };
    let at = list_align.unwrap_or(0);
    // When there is too little room, the center goes first, then what is after the list, and then the right and the left part.
    let mut widths: Vec<usize> = parts.iter().map(Part::width).collect();
    let mut over = widths[..3]
        .iter()
        .chain(&widths[4..7])
        .sum::<usize>()
        .saturating_sub(width);
    for part in [1, 5, 4, 6, 2, 0] {
        let less = over.min(widths[part]);
        widths[part] -= less;
        over -= less;
    }
    // A list in the middle of everything covers the other parts.
    let others: usize = if at == 3 {
        widths[3].min(width) + widths[7]
    } else {
        widths[..3].iter().chain(&widths[4..7]).sum()
    };
    let room = width.saturating_sub(others).min(list.width());
    let left = widths[0] + if at == 0 { room + widths[4] } else { 0 };
    let right = widths[2] + if at == 2 { room + widths[6] } else { 0 };
    let middle = widths[1] + if at == 1 { room + widths[5] } else { 0 };
    let gap = width - left - right;
    let mut starts = [
        0,
        left + (gap / 2).saturating_sub(middle / 2),
        width - right,
        0,
    ];
    let absolute = widths[3] + if at == 3 { room + widths[7] } else { 0 };
    starts[3] = width.saturating_sub(absolute) / 2;
    for (group, &start) in starts.iter().enumerate() {
        let part = &parts[group];
        // The right part is cut at its start, and the others at their end.
        let skip = if group == 2 {
            part.width() - widths[group]
        } else {
            0
        };
        part.put(&mut line, start, skip, widths[group]);
        let mut next = start + widths[group];
        if list_align == Some(group) {
            put_list(&mut line, &list, &markers, focus, next, room);
            next += room;
        }
        parts[group + 4].put(&mut line, next, 0, widths[group + 4]);
    }
    line.used.sort_unstable();
    // A wide character that was cut leaves a space.
    for x in 0..width {
        let next = line.glyphs.get(x + 1).map(|glyph| glyph.width);
        let half = match line.glyphs[x].width {
            2 => next != Some(0),
            0 => x == 0 || line.glyphs[x - 1].width != 2,
            _ => false,
        };
        if half {
            line.glyphs[x] = Glyph::space(line.glyphs[x].look);
        }
    }
    line
}

/// The part of the list around the window that is to be seen, with marks where it goes on.
fn put_list(
    line: &mut Line,
    list: &Part,
    markers: &[Part; 2],
    focus: Option<(usize, usize)>,
    at: usize,
    room: usize,
) {
    if room >= list.width() {
        return list.put(line, at, 0, room);
    }
    let (from, to) = focus.unwrap_or((0, 0));
    let middle = from + (to - from) / 2;
    let start = middle.saturating_sub(room / 2).min(list.width() - room);
    let (mut first, mut count, mut x) = (start, room, at);
    let [before, after] = markers;
    if start > 0 && count > before.width() {
        before.put(line, x, 0, before.width());
        x += before.width();
        first += before.width();
        count -= before.width();
    }
    if start + room < list.width() && count > after.width() {
        count -= after.width();
        after.put(line, x + count, 0, after.width());
    }
    list.put(line, x, first, count);
}

impl Server {
    /// The style that an option has, with its formats.
    pub fn look(&self, context: &Context, name: &str) -> Look {
        let text = self.expand(context, self.text(context.target.into(), name));
        cell::style(&text).look
    }

    /// The rows of the status line, drawn once a second at most unless something changed.
    pub fn status_lines(&mut self, id: u32) {
        let Some(client) = self.clients.get(&id) else {
            return;
        };
        let Some(session) = client.session else {
            return;
        };
        let width = client.width;
        let place = Place {
            session: Some(session),
            ..Place::default()
        };
        let context = Context {
            client: Some(id),
            ..Context::of(self.current_of(id))
        };
        let mut base = self.look(&context, "status-style");
        for (name, colour) in [("status-fg", &mut base.fg), ("status-bg", &mut base.bg)] {
            if let Some(own) =
                Colour::parse(self.text(place, name)).filter(|&own| own != Colour::Default)
            {
                *colour = own;
            }
        }
        let formats = self.array(place, "status-format");
        let mut lines = Vec::new();
        for row in 0..self.status_rows(session) {
            let format = formats
                .iter()
                .find(|(at, _)| *at as usize == row)
                .map_or("", |(_, format)| format);
            lines.push(lay_out(&self.expand_time(&context, format), &base, width));
        }
        if let Some(client) = self.clients.get_mut(&id) {
            client.lines = lines;
            client.status_time = now();
        }
    }

    /// Show a message to a client. Without a time it stays as long as the option says.
    pub fn show_message(&mut self, id: u32, text: &str, time: Option<u64>, ignores_keys: bool) {
        let number = self.counted();
        let Some(session) = self.clients.get(&id).map(|client| client.session) else {
            return;
        };
        let time = time.unwrap_or_else(|| {
            self.number(
                Place {
                    session,
                    ..Place::default()
                },
                "display-time",
            ) as u64
        });
        self.log(&format!(
            "{} message: {text}",
            self.clients
                .get(&id)
                .map(|client| client.name.clone())
                .unwrap_or_default()
        ));
        let Some(client) = self.clients.get_mut(&id) else {
            return;
        };
        if let Some(control) = &mut client.control {
            return control.tell(&format!("%message {text}"));
        }
        client.message = Some(crate::client::Message {
            text: text.to_owned(),
            number,
            ignores_keys,
        });
        client.dirty = true;
        if time > 0 {
            self.after(
                std::time::Duration::from_millis(time),
                crate::queue::Timer::Message(id, number),
            );
        }
    }
}
