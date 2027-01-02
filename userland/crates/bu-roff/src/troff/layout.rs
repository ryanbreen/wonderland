//! Collecting words into lines: filling, hyphenation, and adjustment
//! (groff(7), "Filling" and "Hyphenation").
use super::{input::Item, input::Tok, Device, Font, Troff, HORIZONTAL, INCH, POINT, VERTICAL};
use crate::hyphen;
use std::{fmt, rc::Rc};

/// How a character looks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct Style {
    pub font: Font,
    /// Numbers of the palette.
    pub color: Option<u16>,
    pub fill: Option<u16>,
    /// In thousandths of a point, and nothing on a terminal.
    pub size: i32,
    /// `\H`, when it is not the size, and `\S`.
    pub height: i32,
    pub slant: i32,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Glyph {
    /// The characters to print. One after a backspace shares its column. In the
    /// intermediate language, it is the glyph's name.
    pub text: Rc<str>,
    /// The number of a typesetter's glyph.
    pub id: u16,
    pub width: i64,
    pub style: Style,
    /// The character for hyphenation and sentence ends.
    pub code: char,
    /// It is in the last word of a link, which is laid out already.
    pub linked: bool,
    /// How much of the width `.tkf` or `.cs` added.
    pub track: i32,
}

/// What `\D` draws.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Shape {
    pub kind: char,
    pub numbers: Vec<i64>,
    /// How far the text after it is to the right and down.
    pub width: i64,
    pub down: i64,
    pub style: Style,
}

/// A piece of a line.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Node {
    Glyph(Glyph),
    /// A space between words. `breaks` is false for `\~`.
    Space {
        width: i64,
        breaks: bool,
        /// How many spaces it is made of when a line is adjusted.
        parts: i64,
        /// The width stays as it is in an adjusted line.
        fixed: bool,
        /// Set where `.cu` underlines spaces too.
        style: Option<Style>,
    },
    Motion(i64),
    /// Up by this much, or down when negative.
    Raise(i64),
    /// The background's color changes before a motion or a space.
    Ink(Style),
    Shape(Rc<Shape>),
    /// The kerning between two glyphs, which goes when a line ends there.
    Kern(i64),
    /// `\X`: a command for the driver.
    Special(String, Style),
    /// `.cu` begins or ends, and everything between is underlined.
    Underline(bool, Style),
    Dummy,
    Transparent,
    /// `\:`, where a line may break.
    Break,
    /// `\%`, where a line may break with a hyphen.
    Hyphen,
    /// Such a place that the patterns found, in a word that is on its second
    /// line or a later one.
    Soft,
    /// `\o`: characters centered on one another.
    Over(Vec<Node>, i64),
    /// `\b`: characters above one another.
    Pile(Vec<Node>),
    /// `\z` and `\Z`: printed without moving.
    Zero(Vec<Node>),
    Group(Vec<Node>),
    /// `\x`: extra space above (negative) or below the line.
    Extra(i64),
    /// A hyperlink's start, or its end when empty.
    Link(String),
}

impl Node {
    /// How the first thing in it that is seen looks.
    pub fn style(&self) -> Option<Style> {
        match self {
            Self::Glyph(glyph) => Some(glyph.style),
            Self::Shape(shape) => Some(shape.style),
            Self::Special(_, style) | Self::Ink(style) => Some(*style),
            Self::Over(parts, _) | Self::Pile(parts) | Self::Zero(parts) | Self::Group(parts) => {
                parts.iter().find_map(Self::style)
            }
            _ => None,
        }
    }

    #[inline]
    pub fn width(&self) -> i64 {
        match self {
            Self::Glyph(g) => g.width,
            Self::Space { width, .. }
            | Self::Motion(width)
            | Self::Kern(width)
            | Self::Over(_, width) => *width,
            Self::Shape(shape) => shape.width,
            Self::Pile(nodes) => nodes.iter().map(Self::width).max().unwrap_or(0),
            Self::Group(nodes) => nodes.iter().map(Self::width).sum(),
            _ => 0,
        }
    }

    pub fn over(nodes: Vec<Self>) -> Self {
        let width = nodes.iter().map(Self::width).max().unwrap_or(0);
        Self::Over(nodes, width)
    }
}

pub(crate) fn width(nodes: &[Node]) -> i64 {
    nodes.iter().map(Node::width).sum()
}

/// A glyph repeated over a distance. Those too far to print are only a motion,
/// so that a line of any length takes little memory.
pub(crate) fn repeated(glyph: &Node, distance: i64) -> Node {
    let own = glyph.width().max(1);
    let count = distance / own;
    let printed = count.min(super::tty::COLUMNS);
    let mut row = vec![glyph.clone(); printed as usize];
    if printed < count {
        row.push(Node::Motion((count - printed) * own));
    }
    Node::Group(row)
}

/// A formatted piece as the text it came from (`.asciify`), or, when `whole` is
/// false, with spaces that can be adjusted again (`.unformat`).
pub(crate) fn unformatted(node: &Rc<Node>, whole: bool, items: &mut Vec<Item>) {
    match &**node {
        Node::Space { .. } => items.push(Item::Char(' ')),
        Node::Glyph(glyph) if whole => {
            let mut chars = glyph.text.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) if c != '\\' => items.push(Item::Char(c)),
                (Some('\0'), _) | (None, _) => (),
                _ => items.extend(format!("\\[{}]", glyph.text).chars().map(Item::Char)),
            }
        }
        Node::Group(parts) if whole => {
            for part in parts {
                unformatted(&Rc::new(part.clone()), whole, items);
            }
        }
        Node::Kern(_) => (),
        _ if whole => (),
        _ => items.push(Item::Node(node.clone())),
    }
}

/// `n` rounded to a multiple of what the device can move by.
pub(crate) fn quantum(n: i64, unit: i64) -> i64 {
    if unit == 1 {
        return n;
    }
    (n.abs() + unit / 2 - 1) / unit * unit * n.signum()
}

/// A line under construction.
#[derive(Clone, Debug, Default)]
pub(crate) struct Partial {
    pub nodes: Vec<Node>,
    pub width: i64,
    /// Spaces read but not yet known to be inside the line.
    pub pending: usize,
    /// The background's color of the first of them.
    pub blank: Option<u16>,
    /// How wide they are on a typesetter, and how wide after a sentence.
    pub gap: (i64, i64),
    /// Where the current input line began, from which tabs count.
    pub start: i64,
    /// `\c` was read: the next input line continues this one.
    pub interrupted: bool,
    /// `\p` was read: the line is to be spread at the end of the word.
    pub spread: bool,
    /// A full line was just printed, so spaces before the next word go.
    pub fresh: bool,
    /// The last glyph has a correction before it.
    pub leaned: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Tabs {
    pub stops: Vec<(i64, char)>,
    /// Stops that repeat after the last one.
    pub repeat: Vec<(i64, char)>,
}

impl Tabs {
    fn next(&self, from: i64) -> Option<(i64, char)> {
        if let Some(&stop) = self.stops.iter().find(|(at, _)| *at > from) {
            return Some(stop);
        }
        let mut base = self.stops.last().map_or(0, |s| s.0);
        let period = self.repeat.last().map_or(0, |s| s.0);
        if period <= 0 {
            return None;
        }
        base += (from - base).max(0) / period * period;
        self.repeat
            .iter()
            .map(|&(at, kind)| (base + at, kind))
            .find(|(at, _)| *at > from)
    }
}

impl fmt::Display for Tabs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut words: Vec<String> = Vec::new();
        for (i, list) in [&self.stops, &self.repeat].into_iter().enumerate() {
            for (n, (at, kind)) in list.iter().enumerate() {
                let start = if i == 1 && n == 0 { "T" } else { "" };
                let kind = if *kind == 'L' {
                    String::new()
                } else {
                    kind.to_string()
                };
                words.push(format!("{start}{at}u{kind}"));
            }
        }
        f.write_str(&words.join(" "))
    }
}

/// An environment: everything `.ev` switches (groff(7), "Environments").
#[derive(Clone, Debug)]
pub(crate) struct Env {
    pub partial: Partial,
    /// The device's least motion.
    hor: i64,
    pub fill: bool,
    pub adjust: bool,
    /// `b`, `l`, `r`, or `c`.
    pub alignment: char,
    /// Lines left to center or to set at the right.
    pub center: i64,
    pub right: i64,
    pub length: i64,
    pub previous_length: i64,
    pub indent: i64,
    pub previous_indent: i64,
    /// The next output line's own indentation.
    pub temporary: Option<i64>,
    pub title_length: i64,
    pub previous_title_length: i64,
    pub spacing: i64,
    pub previous_spacing: i64,
    pub line_spacing: i64,
    pub previous_line_spacing: i64,
    /// `.pvs`
    pub after: i64,
    pub previous_after: i64,
    pub font: Font,
    pub previous_font: Font,
    /// The font that a typesetter's style and family make.
    pub face: Font,
    pub family: Rc<str>,
    pub previous_family: Rc<str>,
    pub size: i64,
    pub previous_size: i64,
    /// The size with the font's own factor (`.fzoom`).
    pub drawn: i64,
    pub height: i32,
    pub slant: i32,
    pub color: Option<u16>,
    pub previous_color: Option<u16>,
    pub fill_color: Option<u16>,
    /// The background's color of what the line has last.
    pub ink: Option<u16>,
    pub previous_fill_color: Option<u16>,
    pub space: i64,
    pub sentence: i64,
    /// `.ss`: twelfths of the font's space.
    pub word_space: i64,
    pub sentence_space: i64,
    pub hyphenation: i64,
    /// The language whose patterns divide words (`.hla`).
    pub hyphen_language: String,
    /// The most lines in a row that may end in a hyphen, or -1.
    pub hyphen_limit: i64,
    pub hyphen_run: i64,
    pub hyphen_char: Option<char>,
    pub tabs: Tabs,
    pub tab_glyph: Option<Node>,
    pub leader_glyph: Option<Node>,
    pub control: char,
    pub control_no_break: char,
    /// Input lines left to underline, and whether spaces are too.
    pub underline: i64,
    pub continuous: bool,
    pub margin: Option<(Vec<Node>, i64)>,
    /// `.mc` ended the margin character before a line had it, so the next
    /// line still does.
    pub margin_ends: bool,
    pub margin_shown: bool,
    /// The next line number, and lines left without one.
    pub numbering: Option<i64>,
    /// The number to go on with after `.nm` ended.
    pub next_number: i64,
    /// Number only the multiples of this, with so much space after the number and
    /// before it, in digits.
    pub number_step: i64,
    pub number_space: i64,
    pub number_indent: i64,
    pub unnumbered: i64,
    /// Input lines before a trap, its macro, and whether a line that `\c`
    /// continues counts as one.
    pub input_trap: Option<(i64, String, bool)>,
    /// Whether the next adjusted line is widened from its left end.
    pub from_left: bool,
    pub last_width: i64,
}

impl Env {
    pub fn new(device: Device) -> Self {
        let machine = device.machine();
        // groff's nroff has lines of 65 characters, and a tab stop at every
        // 0.8 inch.
        let (length, tab) = if machine.tty {
            (65 * HORIZONTAL, INCH * 8 / 10)
        } else {
            (machine.inch * 13 / 2, machine.inch / 2)
        };
        let web = device == Device::Html;
        let size = if machine.tty && !web { 0 } else { 10 * POINT };
        let spacing = if machine.tty {
            VERTICAL
        } else {
            machine.inch / 6
        };
        Self {
            partial: Partial::default(),
            hor: machine.hor,
            fill: true,
            adjust: true,
            alignment: 'b',
            center: 0,
            right: 0,
            length,
            previous_length: length,
            indent: 0,
            previous_indent: 0,
            temporary: None,
            title_length: length,
            previous_title_length: length,
            spacing,
            previous_spacing: spacing,
            after: 0,
            previous_after: 0,
            line_spacing: 1,
            previous_line_spacing: 1,
            font: Font::ROMAN,
            previous_font: Font::ROMAN,
            face: Font::ROMAN,
            family: "T".into(),
            previous_family: "T".into(),
            size,
            previous_size: size,
            drawn: size,
            height: 0,
            slant: 0,
            color: None,
            previous_color: None,
            fill_color: None,
            ink: None,
            previous_fill_color: None,
            space: HORIZONTAL,
            sentence: HORIZONTAL,
            word_space: 12,
            sentence_space: 12,
            hyphenation: 4,
            hyphen_language: "en".into(),
            hyphen_limit: -1,
            hyphen_run: 0,
            hyphen_char: None,
            tabs: Tabs {
                stops: vec![],
                repeat: vec![(tab, 'L')],
            },
            tab_glyph: None,
            leader_glyph: None,
            control: '.',
            control_no_break: '\'',
            underline: 0,
            continuous: false,
            margin: None,
            margin_ends: false,
            margin_shown: false,
            numbering: None,
            next_number: 0,
            number_step: 1,
            number_space: 1,
            number_indent: 0,
            unnumbered: 0,
            input_trap: None,
            from_left: true,
            last_width: 0,
        }
    }

    /// How the next character of a terminal looks, or a typesetter's.
    pub fn style(&self) -> Style {
        let tty = self.hor == HORIZONTAL;
        let font = match self.font {
            _ if !tty => self.face,
            font if self.underline > 0 => Font::terminal(font.bold(), true),
            font if self.size > 0 && self.family.starts_with('C') => font.constant(),
            font => font,
        };
        Style {
            font,
            color: self.color,
            fill: self.fill_color,
            size: self.drawn as i32,
            height: self.height,
            slant: self.slant,
        }
    }

    /// The length left for text after this line's indentation.
    pub fn output_length(&self) -> i64 {
        self.length - quantum(self.temporary.unwrap_or(self.indent), self.hor)
    }

    fn space_node(&self, width: i64, breaks: bool) -> Node {
        let style = (self.underline > 0 && self.continuous).then(|| self.style());
        Node::Space {
            width,
            breaks,
            parts: 1,
            fixed: false,
            style,
        }
    }
}

/// Where a line can end: after this many nodes, and whether to add a hyphen
/// or, for a word divided by the patterns, to divide a glyph list.
#[derive(Clone, Copy, Debug)]
struct Point {
    at: usize,
    hyphen: bool,
    width: i64,
}

impl Troff<'_> {
    pub(crate) fn append(&mut self, mut node: Node) {
        self.flush_spaces();
        self.env.partial.fresh = false;
        match &node {
            Node::Glyph(glyph) => self.env.ink = glyph.style.fill,
            Node::Shape(shape) => self.env.ink = shape.style.fill,
            Node::Motion(_) => self.ink(self.env.fill_color),
            _ => (),
        }
        if let (Node::Glyph(glyph), false) = (&mut node, self.dev.tty) {
            let kern = self.joined(glyph);
            if kern != 0 {
                self.env.partial.width += kern;
                self.env.partial.nodes.push(Node::Kern(kern));
            }
            self.env.partial.leaned = false;
            if std::mem::take(&mut self.lean) {
                let size = self.units(i64::from(glyph.style.size));
                let lean = super::faces::scaled(self.metric_of(glyph).left_italic, size);
                if lean != 0 {
                    self.env.partial.width += lean;
                    self.env.partial.nodes.push(Node::Kern(lean));
                    self.env.partial.leaned = true;
                }
            }
        } else if !matches!(node, Node::Dummy | Node::Kern(_)) {
            self.lean = false;
            self.env.partial.leaned = false;
        }
        self.env.partial.width += node.width();
        self.env.partial.nodes.push(node);
    }

    /// The background has this color from here on.
    fn ink(&mut self, fill: Option<u16>) {
        if std::mem::replace(&mut self.env.ink, fill) != fill {
            let style = Style {
                fill,
                ..self.env.style()
            };
            self.env.partial.nodes.push(Node::Ink(style));
        }
    }

    /// Put the spaces read so far into the line: more text follows them.
    pub(crate) fn flush_spaces(&mut self) {
        let count = std::mem::take(&mut self.env.partial.pending);
        if count > 0 && !self.env.partial.fresh {
            // After a sentence, the spaces after the first are as `.ss` says.
            let (space, sentence) = (self.env.space, self.env.sentence);
            let (mut width, wider) = match std::mem::take(&mut self.env.partial.gap) {
                (0, 0) => (count as i64 * space, space + (count as i64 - 1) * sentence),
                gap => gap,
            };
            if wider != width && self.ends_sentence() {
                width = wider;
            }
            let mut node = self.env.space_node(width, true);
            if let Node::Space { fixed, .. } = &mut node {
                *fixed |= matches!(self.env.partial.nodes.last(), Some(Node::Break));
            }
            self.ink(self.env.partial.blank);
            self.push_space(node);
        }
    }

    /// Add a space to the line. After another one it only makes that wider, so
    /// a line breaks where the first of them lets it.
    fn push_space(&mut self, node: Node) {
        self.env.partial.width += node.width();
        match (self.env.partial.nodes.last_mut(), &node) {
            (Some(Node::Space { width, parts, .. }), Node::Space { width: more, .. }) => {
                *width += more;
                *parts += 1;
            }
            _ => self.env.partial.nodes.push(node),
        }
    }

    /// The text of a link ends, which began at a place in the line. Text that is
    /// longer than a line is set like any other. Once it is laid out, a character
    /// after it no longer divides its last word.
    pub(crate) fn settle_link(&mut self, start: usize) {
        let limit = self.env.output_length();
        let nodes = &mut self.env.partial.nodes;
        let start = start.min(nodes.len());
        let short = width(&nodes[start..]) <= limit;
        for node in &mut nodes[start..] {
            // Those already marked stand for a break, and can stretch.
            if let Node::Space { fixed, .. } = node {
                *fixed = short && !*fixed;
            }
        }
        // A few lines at a time, since each line that leaves moves all that wait.
        let waiting = std::mem::take(nodes);
        self.env.partial.width -= width(&waiting);
        for node in waiting {
            let ends = matches!(node, Node::Space { breaks: true, .. });
            self.env.partial.width += node.width();
            self.env.partial.fresh = false;
            self.env.partial.nodes.push(node);
            if ends && self.env.partial.nodes.len() > 1000 {
                self.fill();
            }
        }
        self.fill();
        for node in self.env.partial.nodes.iter_mut().rev() {
            match node {
                Node::Glyph(glyph) => glyph.linked = true,
                Node::Space { breaks: true, .. } | Node::Link(_) => break,
                _ => (),
            }
        }
    }

    /// `.br` in a link, whose text stays in one piece.
    pub(crate) fn break_link(&mut self) {
        if let Some(Node::Space { fixed, .. }) = self.env.partial.nodes.last_mut() {
            *fixed = true;
        }
    }

    /// Add `self.tok` to the line under construction.
    pub(crate) fn add(&mut self) {
        // Most of a document is this.
        if let (Tok::Char(c), None, None) = (&self.tok, self.field, self.env.hyphen_char) {
            return self.add_char(*c);
        }
        match self.tok.clone() {
            Tok::Char(c) => {
                if let Some((_, pad)) = self.field.filter(|(delimiter, _)| *delimiter == c) {
                    self.add_field(c, pad);
                } else if Some(c) == self.env.hyphen_char {
                    self.append(Node::Hyphen);
                } else {
                    self.add_char(c);
                }
            }
            Tok::Quoted(c) => self.add_char(c),
            Tok::Special(name) => {
                if self.add_defined(&name) {
                } else if let Some(node) = self.special(&name) {
                    self.append(node);
                }
            }
            Tok::Escape => {
                if let Some(c) = self.escape {
                    self.add_char(c);
                }
            }
            Tok::Space => {
                self.lean = false;
                if !self.dev.tty {
                    let (space, sentence) = (self.env.space, self.env.sentence);
                    match self.env.partial.pending {
                        0 => self.env.partial.gap = (space, space),
                        _ => {
                            self.env.partial.gap.0 += space;
                            self.env.partial.gap.1 += sentence;
                        }
                    }
                }
                if self.env.partial.pending == 0 {
                    self.env.partial.blank = self.env.fill_color;
                }
                self.env.partial.pending += 1;
            }
            Tok::Fixed => {
                let width = self.env.space;
                match self.env.space_node(width, false) {
                    node @ Node::Space { style: Some(_), .. } => self.append(node),
                    _ => self.append(Node::Motion(width)),
                }
            }
            Tok::Stretch => {
                let node = self.env.space_node(self.env.space, false);
                self.flush_spaces();
                self.env.partial.fresh = false;
                self.push_space(node);
            }
            Tok::Tab => self.tab(false),
            Tok::Leader => self.tab(true),
            Tok::Dummy => self.append(Node::Dummy),
            Tok::Transparent => self.append(Node::Transparent),
            Tok::Hyphen => self.append(Node::Hyphen),
            Tok::Break => self.append(Node::Break),
            Tok::Interrupt => self.env.partial.interrupted = true,
            Tok::Spread => self.env.partial.spread = true,
            Tok::Node(node) => match &*node {
                Node::Group(parts) if !self.dev.tty => {
                    for part in parts {
                        self.append(part.clone());
                    }
                }
                node => self.append(node.clone()),
            },
            _ => (),
        }
    }

    pub(crate) fn add_char(&mut self, c: char) {
        if !self.characters.is_empty() && self.add_defined(c.encode_utf8(&mut [0; 4])) {
            return;
        }
        let cast = self.cast_of(c);
        if let Some(glyph) = cast.and_then(|cast| self.ready.get(&cast)) {
            self.characters_read += 1;
            return self.append(Node::Glyph(glyph));
        }
        if let Some(node) = self.character(c) {
            if let (Some(cast), Node::Glyph(glyph)) = (cast, &node) {
                self.ready.keep(cast, glyph.clone());
            }
            self.append(node);
        }
    }

    /// Add what `.char` made of a character. Its own text can have the character
    /// itself, which is then the usual one.
    fn add_defined(&mut self, name: &str) -> bool {
        let Some((key, value)) = self.characters.remove_entry(name) else {
            return false;
        };
        let nodes = self.defined(&value);
        self.characters.entry(key).or_insert(value);
        self.append(Node::Group(nodes));
        true
    }

    /// Move to the next tab stop, past or under the text up to the next tab
    /// or the end of the line for a right or centered stop.
    fn tab(&mut self, leader: bool) {
        self.flush_spaces();
        let from = if self.line_tabs {
            self.env.partial.width
        } else {
            self.position()
        };
        let Some((stop, kind)) = self.env.tabs.next(from) else {
            return;
        };
        let mut distance = stop - from;
        let mut text = Vec::new();
        if kind != 'L' {
            // Read the text the stop aligns, and leave its end to be read.
            let saved = std::mem::take(&mut self.env.partial);
            loop {
                self.next();
                if matches!(self.tok, Tok::Tab | Tok::Leader | Tok::Newline | Tok::Eof) {
                    self.hold = true;
                    break;
                }
                self.add();
            }
            self.flush_spaces();
            text = std::mem::replace(&mut self.env.partial, saved).nodes;
            distance -= match kind {
                'R' => width(&text),
                _ => width(&text) / self.dev.hor / 2 * self.dev.hor,
            };
            distance = quantum(distance, self.dev.hor);
        }
        let glyph = if leader {
            self.env.leader_glyph.clone()
        } else {
            self.env.tab_glyph.clone()
        };
        match glyph {
            Some(glyph) if glyph.width() > 0 && distance > 0 => {
                let count = distance / glyph.width();
                self.append(Node::Motion(distance - count * glyph.width()));
                self.append(repeated(&glyph, distance));
            }
            _ => self.append(Node::Motion(distance)),
        }
        if self.in_columns() {
            self.web_tag("col 2");
        }
        for node in text {
            self.append(node);
        }
    }

    /// Set the text up to the next delimiter between here and the next tab stop, with
    /// what is left of the room at the padding characters, or after the text when it has
    /// none (groff(7), "Fields").
    fn add_field(&mut self, delimiter: char, pad: char) {
        self.flush_spaces();
        let from = self.position();
        let Some((stop, _)) = self.env.tabs.next(from) else {
            self.say("error: zero field width");
            return;
        };
        let saved = std::mem::take(&mut self.env.partial);
        let mut parts = Vec::new();
        loop {
            self.next();
            match self.tok {
                Tok::Newline | Tok::Eof => {
                    self.hold = true;
                    break;
                }
                Tok::Char(c) if c == delimiter => break,
                Tok::Char(c) if c == pad => {
                    self.flush_spaces();
                    parts.push(std::mem::take(&mut self.env.partial).nodes);
                }
                Tok::Space if pad == ' ' => {
                    parts.push(std::mem::take(&mut self.env.partial).nodes);
                }
                _ => self.add(),
            }
        }
        self.flush_spaces();
        parts.push(std::mem::replace(&mut self.env.partial, saved).nodes);
        if parts.len() == 1 {
            parts.push(vec![]);
        }
        let hor = self.dev.hor;
        let room = (stop - from - parts.iter().map(|p| width(p)).sum::<i64>()) / hor;
        let pads = parts.len() as i64 - 1;
        for (n, nodes) in (0..).zip(parts) {
            if n > 0 {
                let share = room * n / pads - room * (n - 1) / pads;
                self.append(Node::Motion(share * hor));
            }
            for node in nodes {
                self.append(node);
            }
        }
    }

    /// Whether the line so far ends a sentence.
    fn ends_sentence(&self) -> bool {
        for node in self.env.partial.nodes.iter().rev() {
            match node {
                Node::Transparent => (),
                Node::Glyph(g) if g.linked => return false,
                Node::Glyph(g) => match self.flags.get(&g.code) {
                    Some(flags) if flags & 1 != 0 => return true,
                    Some(flags) if flags & 32 != 0 => (),
                    Some(_) => return false,
                    None if matches!(g.code, '.' | '?' | '!') => return true,
                    None if "\"')]*†‡”’".contains(g.code) => (),
                    None => return false,
                },
                _ => return false,
            }
        }
        false
    }

    /// End an input line that is text.
    pub(crate) fn end_input_line(&mut self) {
        if self.env.partial.spread {
            self.env.partial.spread = false;
            self.env.partial.pending = 0;
            self.break_line(true);
        }
        if self.env.underline > 0 {
            self.env.underline -= 1;
            if self.env.underline == 0 {
                self.settle();
                if self.env.continuous && !self.dev.tty {
                    let style = self.env.style();
                    self.env.partial.nodes.push(Node::Underline(false, style));
                }
            }
        }
        let interrupted = std::mem::take(&mut self.env.partial.interrupted);
        let centered = self.env.center > 0 || self.env.right > 0;
        if interrupted {
            self.flush_spaces();
        } else {
            self.env.partial.pending = 0;
            if centered || !(self.env.fill || self.in_link() || self.in_tag()) {
                // A last word that is too long stays in the line.
                self.break_line(false);
            } else if !self.env.partial.nodes.is_empty()
                || (self.touched && !self.env.partial.fresh)
            {
                // The line's end takes the place of an unbreakable space before it.
                if let Some(Node::Space { width, .. }) = self.env.partial.nodes.last() {
                    self.env.partial.width -= width;
                    self.env.partial.nodes.pop();
                }
                self.fill();
                let ended = self.ends_sentence();
                if !self.env.partial.nodes.is_empty() || !self.env.partial.fresh {
                    let extra = if ended { self.env.sentence } else { 0 };
                    let width = self.env.space + extra;
                    self.env.partial.width += width;
                    let node = Node::Space {
                        width,
                        breaks: true,
                        parts: 1,
                        fixed: !self.env.fill,
                        style: None,
                    };
                    self.env.partial.nodes.push(node);
                }
            }
            self.env.center -= i64::from(self.env.center > 0);
            self.env.right -= i64::from(self.env.right > 0);
        }
        self.env.partial.start = self.env.partial.width;
        if let Some((count, name, continues)) = self.env.input_trap.take() {
            if interrupted && continues {
                self.env.input_trap = Some((count, name, continues));
            } else if count > 1 {
                self.env.input_trap = Some((count - 1, name, continues));
            } else {
                self.spring(&name);
            }
        }
    }

    /// Output full lines for as long as the text is too long for one.
    pub(crate) fn fill(&mut self) {
        // A link's text is only laid out once all of it is there.
        while self.env.fill && !self.in_link() && !self.is_web() {
            let limit = self.env.output_length();
            let trailing = match self.env.partial.nodes.last() {
                Some(Node::Space {
                    width,
                    breaks: true,
                    ..
                }) => *width,
                _ => 0,
            };
            if self.env.partial.width - trailing <= limit {
                return;
            }
            let Some((point, fits)) = self.find_break(limit) else {
                // One word without a place to break it.
                return self.give_up();
            };
            if !fits {
                self.warn_line("cannot break line");
            }
            self.divide(point);
        }
    }

    /// Print a single word that is longer than the line.
    fn give_up(&mut self) {
        self.warn_line("cannot break line");
        let nodes = std::mem::take(&mut self.env.partial.nodes);
        self.env.partial.width = 0;
        self.env.partial.fresh = true;
        self.finish(nodes, true, false);
        self.env.partial.start = 0;
    }

    /// The last place where the line fits, or else the first one.
    fn find_break(&mut self, limit: i64) -> Option<(Point, bool)> {
        let nodes = std::mem::take(&mut self.env.partial.nodes);
        let mut best: Option<Point> = None;
        let mut first: Option<Point> = None;
        let (mut at, mut width_) = (0, 0);
        while at < nodes.len() {
            let end = nodes[at..]
                .iter()
                .position(|n| matches!(n, Node::Space { breaks: true, .. }))
                .map_or(nodes.len(), |i| at + i);
            let word = &nodes[at..end];
            let word_width = width(word);
            if width_ + word_width > limit {
                for mut point in self.inner_points(word) {
                    let hyphen = match point.hyphen {
                        true => self.hyphen_width(&word[..point.at]),
                        false => 0,
                    };
                    point.at += at;
                    point.width += width_;
                    if point.width + hyphen <= limit {
                        best = Some(point);
                    } else if first.is_none() {
                        first = Some(point);
                    }
                }
            }
            width_ += word_width;
            if end < nodes.len() {
                let point = Point {
                    at: end,
                    hyphen: false,
                    width: width_,
                };
                if end > 0 && width_ <= limit {
                    best = Some(point);
                } else if first.is_none() && end > 0 {
                    first = Some(point);
                }
                width_ += nodes[end].width();
            }
            if width_ > limit && (best.is_some() || first.is_some()) {
                break;
            }
            at = end + 1;
        }
        self.env.partial.nodes = nodes;
        best.map(|p| (p, true)).or(first.map(|p| (p, false)))
    }

    /// How much wider the first part of a divided word is with its hyphen. The part
    /// loses what brought its last letter closer to the next.
    fn hyphen_width(&self, part: &[Node]) -> i64 {
        if self.dev.tty {
            return HORIZONTAL;
        }
        let ends = part.iter().rev();
        let kern: i64 = ends
            .take_while(|node| matches!(node, Node::Kern(_) | Node::Soft))
            .map(Node::width)
            .sum();
        let last = part.iter().rev().find_map(|node| match node {
            Node::Glyph(glyph) => Some(glyph),
            _ => None,
        });
        let (Some(last), Some(hyphen)) = (last, super::faces::glyph_named("hy")) else {
            return 0;
        };
        let face = self.face_at(last.style.font);
        let width = face.metric(hyphen).unwrap_or_default().width;
        let closer = if self.kerning {
            face.kern(last.id, hyphen)
        } else {
            0
        };
        super::faces::scaled(width + closer, self.units(i64::from(last.style.size))) - kern
    }

    /// The places to break inside a word.
    fn inner_points(&self, word: &[Node]) -> Vec<Point> {
        let letter = |node: &Node| match node {
            Node::Glyph(g) => {
                let code = self.hyphen_codes.get(&g.code).copied().unwrap_or(g.code);
                hyphen::letter(&self.env.hyphen_language, code)
            }
            _ => None,
        };
        let mut points = Vec::new();
        let mut widths = Vec::with_capacity(word.len() + 1);
        let mut total = 0;
        for node in word {
            widths.push(total);
            total += node.width();
        }
        // A hyphenation character in a word replaces the patterns and turns
        // the word's own hyphens off. At its start it is no place to break.
        let start = word.iter().position(|n| *n != Node::Dummy);
        let whole = start.is_some_and(|i| word[i] == Node::Hyphen);
        let own = !word.contains(&Node::Hyphen);
        let marked = word.iter().any(|n| matches!(n, Node::Hyphen | Node::Soft));
        for (i, node) in word.iter().enumerate() {
            let explicit =
                match node {
                    Node::Hyphen
                        if start.is_some_and(|start| i > start)
                            && (widths[i] > 0 || !whole)
                            && i + 1 < word.len()
                            && !word[..i].iter().rfind(|n| **n != Node::Dummy).is_some_and(
                                |n| matches!(n, Node::Break | Node::Space { .. } | Node::Motion(_)),
                            ) =>
                    {
                        Some(true)
                    }
                    Node::Break if widths[i] > 0 => Some(false),
                    Node::Soft => Some(true),
                    Node::Glyph(g) if own && matches!(g.code, '-' | '‐' | '—') => {
                        let before = word[..i].iter().rev().find_map(&letter);
                        let previous = word[..i].iter().rev().find(|n| n.width() > 0);
                        let next = word[i + 1..].iter().find(|n| n.width() > 0);
                        let between = before.is_some()
                            && previous.and_then(letter).is_some()
                            && next.and_then(letter).is_some();
                        between.then_some(false)
                    }
                    _ => None,
                };
            let explicit = explicit.or_else(|| {
                let next = word.get(i + 1)?;
                self.breaks_between(node, next).then_some(false)
            });
            if let Some(hyphen) = explicit {
                points.push(Point {
                    at: i + 1,
                    hyphen,
                    width: widths[i] + node.width(),
                });
            }
        }
        let letter = |node: &Node| match node {
            Node::Glyph(g) if g.linked => None,
            _ => letter(node),
        };
        if !marked && self.may_hyphenate() {
            let mut run: Vec<(usize, char)> = Vec::new();
            for (i, node) in word.iter().map(Some).chain([None]).enumerate() {
                let found = node.and_then(letter);
                match node {
                    Some(Node::Glyph(g)) if matches!(g.code, 'ﬁ' | 'ﬂ') && !g.linked => {
                        // A ligature is not divided.
                        run.push((i, 'f'));
                        run.push((usize::MAX, if g.code == 'ﬁ' { 'i' } else { 'l' }));
                    }
                    Some(_) if found.is_some() => run.extend(found.map(|c| (i, c))),
                    Some(Node::Kern(_)) => {}
                    Some(node)
                        if node.width() == 0
                            && !matches!(node, Node::Dummy | Node::Transparent) => {}
                    _ => {
                        // A letter that stands closer to the word's own hyphen is
                        // a part of that.
                        if matches!(node, Some(Node::Glyph(g)) if g.code == '-')
                            && matches!(word.get(i.wrapping_sub(1)), Some(Node::Kern(_)))
                        {
                            run.pop();
                        }
                        let letters: String = run.iter().map(|(_, c)| c).collect();
                        for position in self.divisions(&letters) {
                            let at = run[position].0;
                            let before = run[position - 1].0.min(at);
                            // `\:` breaks here without a hyphen.
                            if at == usize::MAX || word[before..at].contains(&Node::Break) {
                                continue;
                            }
                            points.push(Point {
                                at,
                                hyphen: true,
                                width: widths[at],
                            });
                        }
                        run.clear();
                    }
                }
            }
            points.sort_by_key(|p| p.at);
        }
        points
    }

    fn divisions(&self, word: &str) -> Vec<usize> {
        // `.hy`: 32 lets the first letter stand alone and 16 the last, 8
        // keeps the first two together, and 4 the last two.
        let mode = self.env.hyphenation;
        // Values that contradict themselves are like 4.
        let contrary = !(0..64).contains(&mode)
            || (mode & 1 != 0 && mode != 1)
            || (mode & 8 != 0 && mode & 32 != 0)
            || (mode & 4 != 0 && mode & 16 != 0);
        let (before, after) = match mode {
            _ if contrary => (2, 3),
            m => (
                if m & 8 != 0 {
                    3
                } else if m & 32 != 0 {
                    1
                } else {
                    2
                },
                if m & 4 != 0 {
                    3
                } else if m & 16 != 0 {
                    1
                } else {
                    2
                },
            ),
        };
        match self.hyphen_words.get(word) {
            Some(positions) => positions.clone(),
            None => hyphen::divide(&self.env.hyphen_language, word, before, after),
        }
    }

    fn may_hyphenate(&self) -> bool {
        let env = &self.env;
        env.hyphenation != 0
            && !(env.hyphen_limit >= 0 && env.hyphen_run >= env.hyphen_limit)
            // `.hy 2`: not in the last line before a trap or the page's end.
            && !(env.hyphenation & 2 != 0
                && self.diversions.is_empty()
                && self.to_trap() <= env.spacing * env.line_spacing)
    }

    /// A word that is divided keeps its other divisions, although the
    /// patterns would find others in what is left of it.
    fn keep_divisions(&self, rest: &mut Vec<Node>) {
        if matches!(rest.first(), None | Some(Node::Space { breaks: true, .. })) {
            return;
        }
        let mut word: Vec<Node> = self
            .env
            .partial
            .nodes
            .iter()
            .rev()
            .take_while(|n| !matches!(n, Node::Space { breaks: true, .. }))
            .cloned()
            .collect();
        word.reverse();
        let before = word.len();
        let more = rest
            .iter()
            .take_while(|n| !matches!(n, Node::Space { breaks: true, .. }));
        word.extend(more.cloned());
        if before == word.len() || word.iter().any(|n| matches!(n, Node::Hyphen | Node::Soft)) {
            return;
        }
        for point in self.inner_points(&word).iter().rev() {
            if point.hyphen && point.at > before {
                rest.insert(point.at - before, Node::Soft);
            }
        }
    }

    /// End a line at `point` and keep the rest for the next one.
    fn divide(&mut self, point: Point) {
        let mut rest = self.env.partial.nodes.split_off(point.at);
        self.keep_divisions(&mut rest);
        let mut line = std::mem::take(&mut self.env.partial.nodes);
        while matches!(line.last(), Some(Node::Kern(_) | Node::Soft)) {
            line.pop();
        }
        if point.hyphen {
            let style = line.iter().rev().find_map(|n| match n {
                Node::Glyph(g) => Some(g.style),
                _ => None,
            });
            let now = self.look();
            if let (Some(style), false) = (style, self.dev.tty) {
                self.env.font = style.font;
                self.env.size = i64::from(style.size);
                self.settle();
            }
            if let Some(Node::Glyph(mut glyph)) = self.special("hy") {
                glyph.style = style.unwrap_or(glyph.style);
                let kern = match line.last() {
                    Some(Node::Glyph(last)) if !self.dev.tty && last.style == glyph.style => {
                        let face = self.face_at(glyph.style.font);
                        super::faces::scaled(face.kern(last.id, glyph.id), self.em())
                    }
                    _ => 0,
                };
                if kern != 0 {
                    line.push(Node::Kern(kern));
                }
                line.push(Node::Glyph(glyph));
            }
            self.restore_look(now);
        }
        let skipped = rest
            .iter()
            .take_while(|n| matches!(n, Node::Space { breaks: true, .. } | Node::Break))
            .count();
        rest.drain(..skipped);
        self.env.partial.nodes = rest;
        self.env.partial.fresh = self.env.partial.nodes.is_empty();
        self.env.partial.width = width(&self.env.partial.nodes);
        self.finish(line, true, point.hyphen);
    }

    /// Print the line under construction. With `spread`, it is adjusted as a
    /// full line is.
    pub(crate) fn break_line(&mut self, spread: bool) {
        self.env.partial.pending = 0;
        self.env.partial.interrupted = false;
        self.env.partial.fresh = false;
        let nodes = std::mem::take(&mut self.env.partial.nodes);
        self.env.partial.width = 0;
        if nodes.is_empty() {
            self.env.partial.start = 0;
            self.start_page();
            return;
        }
        self.finish(nodes, spread, false);
        self.env.partial.start = 0;
        self.env.hyphen_run = 0;
    }

    /// Adjust a line and send it to the page or the diversion.
    fn finish(&mut self, mut nodes: Vec<Node>, full: bool, hyphenated: bool) {
        while matches!(nodes.last(), Some(Node::Space { breaks: true, .. })) {
            nodes.pop();
        }
        self.env.hyphen_run = if hyphenated {
            self.env.hyphen_run + 1
        } else {
            0
        };
        let natural = width(&nodes);
        let room = self.env.output_length() - natural;
        let mut offset = 0;
        // A browser places its lines itself.
        let room = if self.is_web() { 0 } else { room };
        // A line that was broken is adjusted even in centered text.
        let both = self.env.fill && self.env.adjust && self.env.alignment == 'b';
        let alignment = if full && both {
            'b'
        } else if self.env.center > 0 {
            'c'
        } else if self.env.right > 0 {
            'r'
        } else if self.env.fill && self.env.adjust {
            self.env.alignment
        } else {
            'l'
        };
        match alignment {
            'c' => offset = quantum(room.max(0) / 2, self.dev.hor),
            'r' => offset = room.max(0),
            'b' if full && room >= self.dev.hor => self.adjust(&mut nodes, room),
            _ => (),
        }
        self.env.last_width = width(&nodes);
        // Tabs in what is left of the input line count from as far back as the
        // printed line is long, without the spaces that the break took.
        self.env.partial.start -= self.env.last_width;
        let indent = self.env.temporary.take().unwrap_or(self.env.indent) + offset;
        let indent = quantum(indent, self.dev.hor);
        if indent != 0 {
            nodes.insert(0, Node::Motion(indent));
        }
        if let Some((margin, distance)) = &self.env.margin {
            let gap = self.env.length + distance - width(&nodes);
            nodes.push(Node::Motion(quantum(gap, self.dev.hor)));
            nodes.extend(margin.iter().cloned());
            self.env.margin_shown = true;
            if std::mem::take(&mut self.env.margin_ends) {
                self.env.margin = None;
            }
        }
        if let Some(number) = self.env.numbering {
            if self.env.unnumbered > 0 {
                self.env.unnumbered -= 1;
            } else {
                self.env.numbering = Some(number + 1);
                self.env.next_number = number + 1;
                self.set_register("ln", number + 1);
                let mut label = self.line_number(number);
                label.append(&mut nodes);
                nodes = label;
            }
        }
        self.output(nodes);
    }

    /// What stands before a numbered line.
    fn line_number(&mut self, number: i64) -> Vec<Node> {
        let mut label = Vec::new();
        if number % self.env.number_step.max(1) == 0 {
            let digits: Vec<Item> = number.to_string().chars().map(Item::Char).collect();
            label = self.nodes_of(&digits);
        }
        let digit = self.digit_width();
        let ahead = (3 + self.env.number_indent) * digit - width(&label);
        let after = self.env.number_space * digit;
        if label.is_empty() {
            return vec![Node::Motion(ahead.max(0) + after)];
        }
        label.insert(0, Node::Motion(ahead.max(0)));
        label.push(Node::Motion(after));
        label
    }

    /// Widen the spaces of a line by `room` in all, from the left and from
    /// the right on alternate lines so that no side is looser.
    fn adjust(&mut self, nodes: &mut [Node], room: i64) {
        let mut spaces: Vec<(&mut i64, i64)> = nodes
            .iter_mut()
            .filter_map(|n| match n {
                Node::Space {
                    width,
                    parts,
                    fixed: false,
                    ..
                } => Some((width, *parts)),
                _ => None,
            })
            .collect();
        if spaces.is_empty() {
            self.warn_line("cannot adjust line");
            return;
        }
        if !self.env.from_left {
            spaces.reverse();
        }
        self.env.from_left = !self.env.from_left;
        let hor = self.dev.hor;
        let mut left = room / hor;
        let mut count: i64 = spaces.iter().map(|(_, parts)| parts).sum();
        for (space, parts) in spaces {
            // The first places get what does not divide.
            let share = left / count * parts + (left % count).min(parts);
            *space += share * hor;
            left -= share;
            count -= parts;
        }
    }

    pub(crate) fn warn_line(&mut self, what: &str) {
        let inch = self.dev.inch;
        let inches = |at: i64| {
            let tenths = (at * 10 + inch / 2) / inch;
            format!("{}.{}i", tenths / 10, tenths % 10)
        };
        let (mut page, mut at) = (self.page_number, self.top.position);
        if self.dev.tty && self.man.as_ref().is_some_and(|man| man.continuous) {
            // The one long page counts as pages of 68 lines here.
            page += at / (68 * VERTICAL);
            at %= 68 * VERTICAL;
        }
        let mut place = format!("p {page}, {}", inches(at));
        if let Some(inner) = self.diversions.last() {
            place += &format!(", div '{}', {}", inner.name, inches(inner.position));
        }
        if self.warnings.has("break") {
            self.say(&format!("warning [{place}]: {what}"));
        }
    }
}
