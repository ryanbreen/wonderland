//! Output in the language of groff_out(5), which the drivers of the devices read.
use super::{
    faces::NAMELESS,
    layout::{Glyph, Shape, Style},
    look::{Mount, Paint},
    Font, Node, Troff, POINT,
};
use std::io::Write;

/// What the output says so far.
#[derive(Debug, Default)]
pub(crate) struct Page {
    /// The position that the driver is at, unless a line or a page has begun since.
    at: Option<(i64, i64)>,
    /// The fonts that this page has named, by position.
    fonts: Vec<bool>,
    font: Option<Font>,
    size: Option<i32>,
    height: i32,
    slant: i32,
    /// `None` before the first one is said.
    color: Option<Option<u16>>,
    fill: Option<Option<u16>>,
    /// Characters not printed yet, and how they look.
    word: String,
    word_style: Style,
    word_track: i32,
    /// In the text of a defined character.
    inside: bool,
    /// What a browser's driver knows of the lines.
    pub web: super::web::Lines,
}

impl Page {
    /// Another font is at a position, so it has to be named again.
    pub fn forget_font(&mut self, at: usize) {
        if let Some(known) = self.fonts.get_mut(at) {
            *known = false;
            self.font = None;
        }
    }
}

fn paint(command: &str, paint: Option<Paint>) -> String {
    let list = |parts: &[u16]| parts.iter().map(|p| format!(" {p}")).collect::<String>();
    match paint {
        None => format!("{command}d"),
        Some(Paint::Rgb(parts)) => format!("{command}r{}", list(&parts)),
        Some(Paint::Cmy(parts)) => format!("{command}c{}", list(&parts)),
        Some(Paint::Cmyk(parts)) => format!("{command}k{}", list(&parts)),
        Some(Paint::Gray(part)) => format!("{command}g {part}"),
    }
}

impl Troff<'_> {
    fn wanted(&self) -> bool {
        self.settings.pages.is_empty()
            || self
                .settings
                .pages
                .iter()
                .any(|(from, to)| (*from..=*to).contains(&self.page_number))
    }

    /// Text of the document's own for the driver.
    pub(crate) fn out_line(&mut self, text: &str) {
        self.flush_word();
        self.command(text);
    }

    /// The same for a command with something in it.
    fn say_all(&mut self, text: std::fmt::Arguments<'_>) {
        if self.wanted() {
            let _ = self.out.write_fmt(text);
            self.out.push(b'\n');
        }
    }

    /// A command on a line of its own.
    fn command(&mut self, text: &str) {
        if self.wanted() {
            self.out.extend_from_slice(text.as_bytes());
            self.out.push(b'\n');
        }
    }

    pub(crate) fn open_output(&mut self) {
        if self.settings.intermediate {
            let super::Machine {
                inch, hor, vert, ..
            } = self.dev;
            let name = self.settings.device.name();
            let _ = write!(self.out, "x T {name}\nx res {inch} {hor} {vert}\nx init\n");
        }
    }

    pub(crate) fn close_output(&mut self) {
        // Without a page, there is nothing to say.
        if self.settings.intermediate && self.out.ends_with(b"x init\n") {
            self.out.clear();
        } else if self.settings.intermediate {
            let _ = write!(self.out, "x trailer\nV{}\nx stop\n", self.top.length);
        }
    }

    /// The output is for a driver to read, or the approximation of -a.
    pub(crate) fn for_driver(&self) -> bool {
        self.settings.intermediate || self.settings.approximate
    }

    /// A line as text, with the names of special characters in angle brackets.
    pub(crate) fn approximate_line(&mut self, nodes: &[Node]) {
        fn show(nodes: &[Node], text: &mut String) {
            for node in nodes {
                match node {
                    Node::Glyph(glyph) => {
                        let mut chars = glyph.text.chars();
                        match (chars.next(), chars.next()) {
                            (Some('\0'), _) => *text += "<--->",
                            (Some(c), None) => text.push(c),
                            _ if matches!(&*glyph.text, "fi" | "fl") => *text += &glyph.text,
                            _ => *text += &format!("<{}>", glyph.text.trim_start_matches('\\')),
                        }
                    }
                    Node::Zero(parts) | Node::Group(parts) | Node::Over(parts, _) => {
                        show(parts, text);
                    }
                    Node::Pile(parts) => show(parts, text),
                    Node::Space { width, .. } | Node::Motion(width)
                        if *width > 0 && !text.ends_with(' ') =>
                    {
                        text.push(' ');
                    }
                    _ => (),
                }
            }
        }
        let mut text = String::new();
        show(nodes, &mut text);
        self.command(&text);
    }

    pub(crate) fn begin_output(&mut self) {
        if self.settings.approximate {
            return self.command("<beginning of page>");
        }
        let Page {
            color, fill, web, ..
        } = std::mem::take(&mut self.page);
        self.page = Page {
            color,
            fill,
            web,
            ..Page::default()
        };
        let page = self.page_number;
        self.say_all(format_args!("p{page}"));
    }

    /// The page ends, and more follow.
    pub(crate) fn finish_output(&mut self) {
        self.flush_word();
        let length = self.top.length;
        self.say_all(format_args!("V{length}"));
    }

    fn flush_word(&mut self) {
        if !self.page.word.is_empty() {
            let mut word = std::mem::take(&mut self.page.word);
            match self.page.word_track {
                0 => self.say_all(format_args!("t{word}")),
                track => self.say_all(format_args!("u{track} {word}")),
            }
            word.clear();
            self.page.word = word;
        }
    }

    /// Move the driver to a place.
    fn reach(&mut self, h: i64, v: i64) {
        match self.page.at {
            None => self.say_all(format_args!("V{v}\nH{h}")),
            Some((x, y)) => {
                match h - x {
                    0 => (),
                    d if d > 0 && d < h => self.say_all(format_args!("h{d}")),
                    _ => self.say_all(format_args!("H{h}")),
                }
                match v - y {
                    0 => (),
                    d if d > 0 && d < v => self.say_all(format_args!("v{d}")),
                    _ => self.say_all(format_args!("V{v}")),
                }
            }
        }
        self.page.at = Some((h, v));
    }

    fn say_font(&mut self, style: &Style) {
        if self.page.font == Some(style.font) {
            return;
        }
        let at = style.font.0 as usize;
        if self.page.fonts.len() <= at {
            self.page.fonts.resize(at + 1, false);
        }
        if !std::mem::replace(&mut self.page.fonts[at], true) {
            let name = match self.mounts.get(at) {
                Some(Some(Mount::Face(_, number))) => super::faces::face(*number).name.to_owned(),
                Some(Some(Mount::Style(name))) => name.to_string(),
                _ => style.font.name().to_owned(),
            };
            self.say_all(format_args!("x font {at} {name}"));
        }
        self.say_all(format_args!("f{at}"));
        self.page.font = Some(style.font);
        if self.page.slant != 0 {
            self.command("x Slant 0");
            self.page.slant = 0;
        }
    }

    fn say_size(&mut self, style: &Style) {
        if self.page.size != Some(style.size) {
            let size = match self.dev.tty {
                true if self.is_web() => (i64::from(style.size) / POINT).max(1),
                true => 10,
                false => i64::from(style.size),
            };
            self.say_all(format_args!("s{size}"));
            self.page.size = Some(style.size);
            self.page.height = 0;
        }
    }

    fn say_shape(&mut self, style: &Style) {
        if self.page.slant != style.slant {
            self.say_all(format_args!("x Slant {}", style.slant));
            self.page.slant = style.slant;
        }
        if self.page.height != style.height {
            let height = if style.height == 0 {
                style.size
            } else {
                style.height
            };
            self.say_all(format_args!("x Height {height}"));
            self.page.height = style.height;
        }
    }

    fn say_colors(&mut self, style: &Style) {
        if self.settings.colorless || !self.wanted() {
            return;
        }
        let color = style.color.filter(|_| self.colors);
        if self.page.color != Some(color) {
            let value = color.map(|c| self.palette.paint(c));
            self.command(&paint("m", value));
            self.page.color = Some(color);
        }
        self.say_fill(style);
    }

    fn say_fill(&mut self, style: &Style) {
        if self.settings.colorless || !self.wanted() {
            return;
        }
        let fill = style.fill.filter(|_| self.colors);
        if self.page.fill != Some(fill) {
            let value = fill.map(|c| self.palette.paint(c));
            self.command(&paint("DF", value));
            self.page.fill = Some(fill);
        }
    }

    fn write_glyph(&mut self, glyph: &Glyph, h: i64, v: i64, still: bool) {
        let mut chars = glyph.text.chars();
        let single = chars
            .next()
            .filter(|c| *c != '\0' && chars.next().is_none());
        // The formatter's own lines have no name, so their number is one.
        if let Some(c) = single.filter(|c| glyph.id == NAMELESS && !c.is_ascii()) {
            let named = Glyph {
                text: format!("u{:04X}", c as u32).into(),
                ..glyph.clone()
            };
            return self.write_glyph(&named, h, v, still);
        }
        if let Some(c) = single.filter(|_| !still) {
            if !self.page.word.is_empty()
                && self.page.at == Some((h, v))
                && self.page.word_style == glyph.style
                && self.page.word_track == glyph.track
            {
                self.page.word.push(c);
                self.page.at = Some((h + glyph.width, v));
                return;
            }
        }
        self.flush_word();
        self.say_font(&glyph.style);
        self.say_size(&glyph.style);
        self.say_shape(&glyph.style);
        self.reach(h, v);
        self.say_colors(&glyph.style);
        match single {
            Some(c) if still => {
                if self.wanted() {
                    let _ = write!(self.out, "c{c}");
                }
            }
            Some(c) => {
                self.page.word.push(c);
                self.page.word_style = glyph.style;
                self.page.word_track = glyph.track;
                self.page.at = Some((h + glyph.width, v));
            }
            None => match glyph.text.strip_prefix('\0') {
                Some(code) => self.say_all(format_args!("N{code}")),
                None => self.say_all(format_args!("C{}", glyph.text)),
            },
        }
    }

    fn write_shape(&mut self, shape: &Shape, h: i64, v: i64) {
        self.flush_word();
        self.reach(h, v);
        self.say_colors(&shape.style);
        self.say_size(&shape.style);
        let numbers: String = shape.numbers.iter().map(|n| format!(" {n}")).collect();
        self.say_all(format_args!("D{}{numbers}", shape.kind));
        let (h, v) = match shape.kind {
            't' => (h, v),
            _ => (h + shape.width, v + shape.down),
        };
        self.page.at = Some((h, v));
    }

    /// Say everything that a command for the driver may depend on.
    fn prepare(&mut self, style: &Style, h: i64, v: i64) {
        self.flush_word();
        self.reach(h, v);
        self.say_font(style);
        self.say_size(style);
        self.say_shape(style);
        if !self.page.inside {
            self.page.at = None;
        }
        self.reach(h, v);
        self.say_colors(style);
    }

    /// Write a finished line that starts at a place, and end it.
    pub(crate) fn write_line(&mut self, nodes: &[Node], h: i64, v: i64, above: i64, below: i64) {
        self.describe_line();
        let (h, v) = self.write_nodes(nodes, h, v, false);
        self.flush_word();
        if self.page.at.is_some() {
            self.reach(h, v);
        }
        self.say_all(format_args!("n{above} {below}"));
        self.page.at = None;
    }

    /// Returns where the next glyph would go.
    fn write_nodes(&mut self, nodes: &[Node], mut h: i64, mut v: i64, still: bool) -> (i64, i64) {
        for (i, node) in nodes.iter().enumerate() {
            // Room before the first text takes the background too.
            if self.page.fill.is_none()
                && !self.page.inside
                && matches!(
                    node,
                    Node::Motion(_) | Node::Raise(_) | Node::Space { breaks: false, .. }
                )
            {
                if let Some(style) = nodes[i..].iter().find_map(Node::style) {
                    self.reach(h, v);
                    self.say_fill(&style);
                }
            }
            match node {
                Node::Glyph(glyph) => self.write_glyph(glyph, h, v, still),
                Node::Underline(on, style) => {
                    self.prepare(style, h, v);
                    self.say_all(format_args!("x u {}", i64::from(*on)));
                }
                Node::Space { breaks, .. } => {
                    self.flush_word();
                    if *breaks && self.wanted() {
                        self.out.push(b'w');
                    }
                }
                Node::Raise(n) => v -= n,
                Node::Ink(style) => {
                    self.flush_word();
                    self.reach(h, v);
                    self.say_fill(style);
                }
                Node::Shape(shape) => {
                    self.write_shape(shape, h, v);
                    v += shape.down;
                }
                Node::Over(parts, width) => {
                    for part in parts {
                        let at = h + super::quantum((width - part.width()) / 2, self.dev.hor);
                        self.write_nodes(std::slice::from_ref(part), at, v, true);
                    }
                }
                Node::Pile(parts) => {
                    let step = self.pile_step();
                    let mut y = v + (parts.len() as i64 - 1) * step / 2;
                    for part in parts.iter().rev() {
                        self.write_nodes(std::slice::from_ref(part), h, y, true);
                        y -= step;
                    }
                }
                Node::Zero(parts) => {
                    let only = matches!(parts[..], [Node::Glyph(_)]);
                    self.write_nodes(parts, h, v, only);
                }
                Node::Group(parts) => {
                    let outer = std::mem::replace(&mut self.page.inside, true);
                    (_, v) = self.write_nodes(parts, h, v, still);
                    self.page.inside = outer;
                }
                Node::Special(command, style) => {
                    self.prepare(style, h, v);
                    self.say_all(format_args!("x X {command}"));
                }
                Node::Link(target) => {
                    let target = target.replace(char::is_control, "");
                    self.flush_word();
                    self.page.at = None;
                    self.reach(h, v);
                    self.command(format!("x X tty: link {target}").trim_end());
                }
                _ => (),
            }
            h += node.width();
        }
        (h, v)
    }

    /// How far apart the glyphs of `\b` stand.
    pub(crate) fn pile_step(&self) -> i64 {
        if self.dev.tty {
            super::VERTICAL
        } else {
            self.em()
        }
    }

    /// The name of a color as its register has it.
    pub(crate) fn color_name(&self, color: Option<u16>) -> String {
        self.palette.name(color).to_owned()
    }

    /// The size in points as a decimal fraction.
    pub(crate) fn points(&self, size: i64) -> String {
        if self.dev.tty && !self.is_web() {
            return "10".into();
        }
        let text = format!("{}.{:03}", size / POINT, size % POINT);
        text.trim_end_matches('0').trim_end_matches('.').to_owned()
    }

    /// The least and the most that the line's baseline and its glyphs reach above
    /// and below where it starts: `st`, `sb`, `rst`, and `rsb` of `\w`.
    pub(crate) fn reaches(&self, nodes: &[Node]) -> [i64; 4] {
        let mut out = Reach::default();
        self.measure_nodes(nodes, 0, &mut out);
        [out.high, out.low, out.top, out.bottom]
    }

    fn measure_nodes(&self, nodes: &[Node], mut up: i64, out: &mut Reach) -> i64 {
        for node in nodes {
            match node {
                Node::Glyph(glyph) => {
                    let (height, depth) = if self.dev.tty {
                        (0, 0)
                    } else {
                        let size = i64::from(glyph.style.size);
                        let metric = self.metric_of(glyph);
                        let scale = |n| super::faces::scaled(n, self.units(size));
                        (scale(metric.height), scale(metric.depth))
                    };
                    out.cover(up + height, up - depth);
                }
                Node::Raise(n) => up = out.go(up + n),
                Node::Shape(shape) => up = out.go(up - shape.down),

                Node::Zero(parts) => {
                    let mut inner = Reach::default();
                    self.measure_nodes(parts, up, &mut inner);
                    out.cover(inner.top, inner.bottom);
                }
                Node::Group(parts) => {
                    let mut inner = Reach::default();
                    up = self.measure_nodes(parts, up, &mut inner);
                    out.cover(inner.top, inner.bottom);
                }
                _ => (),
            }
        }
        up
    }
}

#[derive(Default)]
struct Reach {
    high: i64,
    low: i64,
    top: i64,
    bottom: i64,
}

impl Reach {
    fn cover(&mut self, top: i64, bottom: i64) {
        self.top = self.top.max(top);
        self.bottom = self.bottom.min(bottom);
    }

    fn go(&mut self, up: i64) -> i64 {
        self.high = self.high.max(up);
        self.low = self.low.min(up);
        self.cover(up, up);
        up
    }
}
