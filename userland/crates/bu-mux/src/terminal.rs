//! The terminal outside: what it can do, and the shortest way from what it shows to what it should show.
use crate::cell::{self, Colour, Glyph, Look};
use bu_terminfo::Entry;
use libvt::Picture;
use std::{ffi::OsStr, sync::Arc};

#[rustfmt::skip]
const FEATURES: [&str; 20] = [
    "256", "bpaste", "ccolour", "clipboard", "cstyle", "extkeys", "focus", "hyperlinks", "ignorefkeys", "margins", "mouse", "osc7",
    "overline", "rectfill", "RGB", "sixel", "strikethrough", "sync", "title", "usstyle",
];

const fn feature(name: &str) -> u32 {
    let mut at = 0;
    while at < FEATURES.len() {
        let (a, b) = (FEATURES[at].as_bytes(), name.as_bytes());
        let mut same = a.len() == b.len();
        let mut i = 0;
        while same && i < a.len() {
            same = a[i] == b[i];
            i += 1;
        }
        if same { return 1 << at; }
        at += 1;
    }
    panic!("no such feature")
}

pub const COLORS_256: u32 = feature("256");
pub const PASTE: u32 = feature("bpaste");
pub const CURSOR_COLOUR: u32 = feature("ccolour");
pub const CLIPBOARD: u32 = feature("clipboard");
pub const CURSOR_STYLE: u32 = feature("cstyle");
pub const EXTENDED_KEYS: u32 = feature("extkeys");
pub const FOCUS: u32 = feature("focus");
pub const LINKS: u32 = feature("hyperlinks");
pub const MOUSE: u32 = feature("mouse");
pub const PATH: u32 = feature("osc7");
pub const OVERLINE: u32 = feature("overline");
pub const RGB: u32 = feature("RGB");
pub const SIXEL: u32 = feature("sixel");
pub const STRIKE: u32 = feature("strikethrough");
pub const SYNC: u32 = feature("sync");
pub const TITLE: u32 = feature("title");
pub const LINES: u32 = feature("usstyle");

/// The features with these names, separated by commas or colons.
pub fn named(list: &str) -> u32 {
    let one = |name: &str| FEATURES.iter().position(|known| known.eq_ignore_ascii_case(name)).map_or(0, |at| 1 << at);
    list.split([',', ':']).fold(0, |all, name| all | one(name))
}

#[derive(Default)]
pub struct Terminal {
    pub entry: Option<Entry>,
    pub overrides: Vec<String>,
    pub has: u32,
    /// What someone or the terminal said that it has. What its entry in terminfo says is not among it.
    pub told: u32,
    pub colors: u32,
    /// What it answers when asked for its name (XTVERSION).
    pub kind: String,
    pub utf8: bool,
    /// One without UTF-8 shows the characters of ISO 8859-1, a byte for each.
    pub raw_bytes: bool,
    /// The graphics of lines that one with UTF-8 has as letters nevertheless.
    pub letters: Vec<char>,
    /// Programs in panes hear of the focus.
    pub wants_focus: bool,
    /// Its colors of text and background, once it has told them.
    pub outside: [Option<libvt::Color>; 2],
    pub enter: Vec<u8>,
    pub leave: Vec<u8>,
    /// Whether an erased line has the color of the pen.
    erases_with_color: bool,
    italics: bool,
    dim: bool,
}

impl Terminal {
    /// Look a terminal up. `given` has the features that options and the command line name for it,
    /// and `overrides` the parts of `terminal-overrides` for it.
    pub fn new(term: &str, given: u32, overrides: &[String], utf8: bool) -> Result<Self, String> {
        let entry = Entry::load(OsStr::new(term)).map_err(|_| format!("missing or unsuitable terminal: {term}"))?;
        let text = |key: &str| entry.text(key).map(<[u8]>::to_vec);
        if !text("cup").is_some_and(|cup| cup.starts_with(b"\x1b[")) { return Err("terminal does not support cup".to_owned()); }
        let mut own = Self { has: given, told: given | PASTE | FOCUS | TITLE, utf8, colors: entry.number("colors").and_then(|n| u32::try_from(n).ok()).unwrap_or(0), ..Self::default() };
        if own.colors >= 256 { own.has |= COLORS_256; }
        if own.colors >= 1 << 24 { own.has |= RGB; }
        let modern = term.starts_with("xterm") || term.starts_with("tmux") || term.starts_with("screen") || term.starts_with("rxvt");
        if text("kmous").is_some() || modern { own.has |= MOUSE | PASTE; }
        if text("smxx").is_some() || modern { own.has |= STRIKE; }
        if term.starts_with("tmux") { own.has |= OVERLINE | LINES | TITLE; }
        for part in overrides {
            let (name, _) = part.split_once('=').unwrap_or((part, ""));
            match name {
                "Tc" | "RGB" => own.has |= RGB,
                "Smulx" | "Setulc" => own.has |= LINES,
                "Smol" => own.has |= OVERLINE,
                "smxx" => own.has |= STRIKE,
                "Ms" => own.has |= CLIPBOARD,
                "Ss" | "Se" => own.has |= CURSOR_STYLE,
                "Cs" | "Cr" => own.has |= CURSOR_COLOUR,
                "Sync" => own.has |= SYNC,
                "Hls" => own.has |= LINKS,
                "Sxl" => own.has |= SIXEL,
                "Tc@" | "RGB@" => own.has &= !RGB,
                _ => {}
            }
        }
        if own.has & RGB != 0 { own.colors = 1 << 24; } else if own.has & COLORS_256 != 0 { own.colors = own.colors.max(256); }
        let off = |name: &str| overrides.iter().any(|part| part.strip_suffix('@') == Some(name));
        if !off("smcup") {
            own.enter = text("smcup").unwrap_or_default();
            own.leave = text("rmcup").unwrap_or_default();
        }
        own.erases_with_color = !term.starts_with("screen") && !term.starts_with("tmux") && !term.starts_with("vt");
        own.italics = text("sitm").is_some();
        own.dim = text("dim").is_some() || modern;
        own.entry = Some(entry);
        own.overrides = overrides.to_vec();
        Ok(own)
    }

    pub fn can(&self, feature: u32) -> bool { self.has & feature != 0 }

    /// What its attributes (DA) say about it: a 4 among them stands for sixels. Whether that is news.
    pub fn learn_attributes(&mut self, attributes: &[u8]) -> bool {
        let has = attributes.strip_prefix(b"?").is_some_and(|numbers| numbers.split(|&byte| byte == b';').skip(1).any(|number| number == b"4"));
        if !has || self.can(SIXEL) { return false; }
        (self.has, self.told) = (self.has | SIXEL, self.told | SIXEL);
        true
    }

    pub fn features(&self) -> String {
        FEATURES.iter().enumerate().filter(|(at, _)| self.told >> at & 1 != 0).map(|(_, name)| *name).collect::<Vec<_>>().join(",")
    }

    /// What the name that a terminal told says about it.
    pub fn learn(&mut self, kind: &str) {
        self.kind = kind.to_owned();
        let has = match kind {
            _ if kind.starts_with("tmux ") => named("256,RGB,bpaste,ccolour,clipboard,cstyle,extkeys,focus,mouse,overline,strikethrough,title,usstyle,hyperlinks"),
            _ if kind.starts_with("XTerm(") => named("256,bpaste,ccolour,clipboard,cstyle,extkeys,focus,mouse,strikethrough,title"),
            _ if kind.starts_with("iTerm2 ") => named("256,RGB,bpaste,clipboard,cstyle,extkeys,focus,mouse,strikethrough,sync,title,usstyle,hyperlinks"),
            _ if kind.starts_with("mintty ") => named("256,RGB,bpaste,ccolour,clipboard,cstyle,extkeys,focus,mouse,overline,strikethrough,title,usstyle"),
            _ if kind.starts_with("foot(") => named("256,RGB,bpaste,ccolour,clipboard,cstyle,extkeys,focus,mouse,overline,strikethrough,sync,title,usstyle,hyperlinks"),
            _ => 0,
        };
        self.has |= has;
        self.told |= has;
        if self.has & RGB != 0 { self.colors = 1 << 24; }
    }

    /// What it gets first.
    pub fn begin(&self) -> Vec<u8> {
        let mut out = self.enter.clone();
        out.extend_from_slice(&self.key_modes());
        out.extend_from_slice(b"\x1b[H\x1b[2J");
        if self.can(PASTE) { out.extend_from_slice(b"\x1b[?2004h"); }
        out
    }

    /// What the terminal is to send for keys, and whether it tells of its focus. That is the same whatever it shows.
    fn key_modes(&self) -> Vec<u8> {
        let mut out = b"\x1b[?1h\x1b=".to_vec();
        if self.can(FOCUS) { out.extend_from_slice(if self.wants_focus { b"\x1b[?1004h" } else { b"\x1b[?1004l" }); }
        if self.can(EXTENDED_KEYS) { out.extend_from_slice(b"\x1b[>4;2m"); }
        out
    }

    /// Questions, which are answered by those that know them. They come with the first screen, so that no answer
    /// reaches the shell of a client that leaves before it.
    pub fn questions(&self) -> &'static [u8] { if self.can(MOUSE) { b"\x1b[c\x1b[>c\x1b[>q\x1b]10;?\x1b\\\x1b]11;?\x1b\\" } else { b"" } }

    /// What it gets last. Without a screen, nobody knows what the last one had set.
    pub fn end(&self, screen: Option<&Screen>) -> Vec<u8> {
        let mut out = b"\x1b[r\x1b[m".to_vec();
        if screen.map_or(self.can(MOUSE), |screen| screen.mouse != 0) { out.extend_from_slice(b"\x1b[?1006l\x1b[?1000l\x1b[?1002l\x1b[?1003l"); }
        if self.can(PASTE) { out.extend_from_slice(b"\x1b[?2004l"); }
        if self.can(FOCUS) { out.extend_from_slice(b"\x1b[?1004l"); }
        if self.can(EXTENDED_KEYS) { out.extend_from_slice(b"\x1b[>4m"); }
        if screen.map_or(self.can(CURSOR_STYLE), |screen| screen.shape != 0) { out.extend_from_slice(b"\x1b[2 q"); }
        if screen.map_or(self.can(CURSOR_COLOUR), |screen| screen.cursor_colour.is_some()) { out.extend_from_slice(b"\x1b]112\x07"); }
        out.extend_from_slice(b"\x1b[?1l\x1b>\x1b[H\x1b[2J\x1b[?25h");
        out.extend_from_slice(&self.leave);
        out
    }
}

/// All that a terminal shows.
#[derive(Clone, Default, PartialEq)]
pub struct Screen {
    pub w: usize,
    pub h: usize,
    pub cells: Vec<Glyph>,
    /// Where the cursor is, if it can be seen.
    pub cursor: Option<(usize, usize)>,
    /// DECSCUSR, or 0 for the terminal's own.
    pub shape: u8,
    pub cursor_colour: Option<u32>,
    pub title: Option<String>,
    pub path: Option<String>,
    /// 0, 1000, 1002, or 1003.
    pub mouse: u16,
    /// Pastes come in brackets.
    pub pastes: bool,
    /// The addresses of links in it, by their numbers.
    pub links: std::collections::BTreeMap<u32, String>,
    /// The rows of pictures in it. A cell that belongs to one has its number as that of its link.
    pub pictures: std::collections::BTreeMap<u32, Piece>,
    /// How many points they have together on the terminal.
    pub picture_points: usize,
}

#[derive(Clone, PartialEq)]
pub struct Piece {
    pub picture: Arc<Picture>,
    pub row: usize,
    /// The size of a cell of the terminal in pixels.
    pub cell: (usize, usize),
}

impl Screen {
    pub fn new(w: usize, h: usize) -> Self { Self::within(Vec::new(), w, h) }

    /// An empty one in the memory of another: a new one for each key costs more than the drawing.
    pub fn within(mut cells: Vec<Glyph>, w: usize, h: usize) -> Self {
        cells.clear();
        cells.resize(w * h, Glyph::space(Look::default()));
        Self { w, h, cells, ..Self::default() }
    }

    pub fn row(&self, y: usize) -> &[Glyph] { &self.cells[y * self.w..(y + 1) * self.w] }

    /// Put glyphs on a row, as many as fit up to a column.
    pub fn put(&mut self, x: usize, y: usize, end: usize, glyphs: &[Glyph]) {
        if y >= self.h || x >= self.w { return; }
        let room = end.min(self.w).saturating_sub(x);
        let count = glyphs.len().min(room);
        let at = y * self.w + x;
        if count == 0 { return; }
        self.cells[at..at + count].copy_from_slice(&glyphs[..count]);
        self.part(x, y);
        self.part(x + count, y);
    }

    /// Something else came to one side of this column: half of a wide character is a space.
    fn part(&mut self, x: usize, y: usize) {
        let at = y * self.w + x;
        let has_first = x > 0 && self.cells[at - 1].width == 2;
        let has_second = x < self.w && self.cells[at].width == 0;
        if has_first && !has_second { self.cells[at - 1] = Glyph::space(self.cells[at - 1].look); }
        if has_second && !has_first { self.cells[at] = Glyph::space(self.cells[at].look); }
    }

    pub fn fill(&mut self, x: usize, y: usize, w: usize, h: usize, glyph: Glyph) {
        let end = x.saturating_add(w).min(self.w);
        if x >= end { return; }
        for row in y..y.saturating_add(h).min(self.h) {
            self.cells[row * self.w + x..row * self.w + end].fill(glyph);
            self.part(x, row);
            self.part(end, row);
        }
    }
}

struct Writer<'a> {
    terminal: &'a Terminal,
    out: Vec<u8>,
    look: Look,
    /// Where the cursor is, if that is known.
    at: Option<(usize, usize)>,
    links: &'a std::collections::BTreeMap<u32, String>,
    graphics: bool,
}

impl Writer<'_> {
    fn text(&mut self, text: &str) { self.out.extend_from_slice(text.as_bytes()); }

    fn go(&mut self, x: usize, y: usize) {
        match self.at {
            Some(at) if at == (x, y) => return,
            Some((from, row)) if row == y && x > from => self.text(&if x - from == 1 { "\x1b[C".to_owned() } else { format!("\x1b[{}C", x - from) }),
            _ => self.text(&format!("\x1b[{};{}H", y + 1, x + 1)),
        }
        self.at = Some((x, y));
    }

    /// The look that this terminal can give.
    fn within(&self, look: &Look) -> Look {
        let mut look = Look { attrs: look.attrs & !cell::ACS, ..*look };
        look.fg = look.fg.within(self.terminal.colors);
        // Without colors, letters on another background than black are reversed.
        if self.terminal.colors < 8 && !matches!(look.bg.within(8), Colour::Basic(0) | Colour::Default | Colour::Terminal) { look.attrs |= cell::REVERSE; }
        look.bg = look.bg.within(self.terminal.colors);
        for colour in [&mut look.fg, &mut look.bg, &mut look.line] { if *colour == Colour::Terminal { *colour = Colour::Default; } }
        if !self.terminal.can(LINES) {
            look.line = Colour::Default;
            if look.attrs & cell::LINES != 0 { look.attrs = look.attrs & !cell::LINES | cell::UNDERSCORE; }
        }
        let lacks = [(OVERLINE, cell::OVERLINE), (STRIKE, cell::STRIKE)];
        for (feature, bit) in lacks { if !self.terminal.can(feature) { look.attrs &= !bit; } }
        if !self.terminal.italics && look.attrs & cell::ITALICS != 0 { look.attrs = look.attrs & !cell::ITALICS | cell::REVERSE; }
        if !self.terminal.dim { look.attrs &= !cell::DIM; }
        if !self.terminal.can(LINKS) || !self.links.contains_key(&look.link) { look.link = 0; }
        look
    }

    fn wear(&mut self, look: &Look) {
        let look = self.within(look);
        if look == self.look { return; }
        let mut text = String::new();
        cell::sgr(&look, &self.look, &mut text);
        self.text(&text);
        if look.link != self.look.link {
            let link = self.links.get(&look.link).map(|address| format!("\x1b]8;id=tmux{:X};{address}\x1b\\", look.link));
            self.text(&link.unwrap_or_else(|| "\x1b]8;;\x1b\\".to_owned()));
        }
        self.look = look;
    }

    fn glyph(&mut self, glyph: &Glyph) {
        self.wear(&glyph.look);
        let has_letter = !glyph.ch.is_ascii() && (!self.terminal.utf8 || self.terminal.letters.contains(&glyph.ch));
        let line = if has_letter { graphic(glyph.ch) } else { None };
        if line.is_some() != self.graphics {
            self.graphics = line.is_some();
            self.text(if self.graphics { "\x1b(0" } else { "\x1b(B" });
        }
        if glyph.ch.is_ascii() || self.terminal.utf8 && line.is_none() {
            for c in std::iter::once(glyph.ch).chain(glyph.marks.into_iter().filter(|&mark| mark != '\0')) {
                // Neither a byte that is no UTF-8 nor a control goes out: together they could be a command.
                let c = if c.is_control() { char::REPLACEMENT_CHARACTER } else { crate::text::seen(c) };
                self.out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
            }
        } else {
            let own = u8::try_from(u32::from(glyph.ch)).ok().filter(|&byte| self.terminal.raw_bytes && byte >= 0xa0);
            for _ in 0..glyph.width { self.out.push(line.or(own).unwrap_or(b'_')); }
        }
    }
}

/// The letter that stands for a line graphic in the alternate character set.
fn graphic(ch: char) -> Option<u8> {
    Some(match ch {
        '┘' | '┛' | '╝' | '╯' => b'j',
        '┐' | '┓' | '╗' | '╮' => b'k',
        '┌' | '┏' | '╔' | '╭' => b'l',
        '└' | '┗' | '╚' | '╰' => b'm',
        '┼' | '╋' | '╬' => b'n',
        '─' | '━' | '═' => b'q',
        '├' | '┣' | '╠' => b't',
        '┤' | '┫' | '╣' => b'u',
        '┴' | '┻' | '╩' => b'v',
        '┬' | '┳' | '╦' => b'w',
        '│' | '┃' | '║' => b'x',
        '·' => b'~',
        '↓' => b'.',
        '↑' => b'-',
        '←' => b',',
        '→' => b'+',
        '▒' => b'a',
        '█' => b'0',
        _ => return None,
    })
}

/// The graphics that every terminal with that set has: its letters from 0x60 on are of the VT100.
pub fn graphics() -> impl Iterator<Item = char> {
    ('\u{b7}'..='\u{259f}').filter(|&c| graphic(c).is_some_and(|letter| letter >= 0x60))
}

/// How far rows moved up (or down, if less than 0) between two screens, and from which row to which.
fn moved(before: &Screen, now: &Screen, changed: &[bool]) -> Option<(usize, usize, isize)> {
    use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher, Hash, Hasher};
    let sum = |screen: &Screen, y: usize| {
        let mut hasher = BuildHasherDefault::<DefaultHasher>::default().build_hasher();
        for glyph in screen.row(y) { (glyph.ch, glyph.look.attrs).hash(&mut hasher); }
        hasher.finish()
    };
    let top = changed.iter().position(|changed| *changed)?;
    let bottom = changed.iter().rposition(|changed| *changed)?;
    let rows = bottom + 1 - top;
    if rows < 5 { return None; }
    let old: Vec<u64> = (top..=bottom).map(|y| sum(before, y)).collect();
    let new: Vec<u64> = (top..=bottom).map(|y| sum(now, y)).collect();
    let still = old.iter().zip(&new).filter(|(a, b)| a == b).count();
    let mut best = (still + rows / 4, None);
    for by in 1..rows - 2 {
        let up = new.iter().zip(&old[by..]).filter(|(a, b)| a == b).count();
        let down = old.iter().zip(&new[by..]).filter(|(a, b)| a == b).count();
        if up > best.0 { best = (up, Some((top, bottom, by as isize))); }
        if down > best.0 { best = (down, Some((top, bottom, -(by as isize)))); }
    }
    best.1
}

/// Draw the pictures whose cells were written. A row of one that something lies over is not drawn, and neither is one in the last
/// row, after which terminals scroll.
fn draw_pictures(writer: &mut Writer, shown: &Screen, now: &Screen) {
    let mut all: Vec<(usize, usize, &Piece, usize)> = Vec::new();
    // Where each of them goes on: the place, the picture, and its row.
    let mut next = std::collections::BTreeMap::new();
    for y in 0..now.h - 1 {
        let mut x = 0;
        for run in now.row(y).chunk_by(|a, b| a.look.link == b.look.link) {
            let at = x;
            x += run.len();
            let Some(piece) = now.pictures.get(&run[0].look.link).filter(|piece| piece.picture.cells.0 == run.len()) else { continue };
            if shown.row(y)[at..x] == *run { continue; }
            let picture = Arc::as_ptr(&piece.picture);
            let index = next.remove(&(at, y, picture, piece.row)).unwrap_or(all.len());
            match all.get_mut(index) { Some((.., rows)) => *rows += 1, None => all.push((at, y, piece, 1)) }
            next.insert((at, y + 1, picture, piece.row + 1), index);
        }
    }
    for (x, y, first, rows) in all {
        writer.go(x, y);
        first.picture.draw(first.row..first.row + rows, first.cell, &mut writer.out);
        writer.at = None;
    }
}

/// The bytes that turn what the terminal shows into something else. Without `before`, or with one of another size, nothing is
/// known of it, and so all of its modes are set too, whatever was sent before.
/// It is of no use afterwards, because its rows move with those of the terminal. With `rows` no other ones can have changed.
pub fn update(terminal: &Terminal, before: Option<&mut Screen>, now: &Screen, rows: Option<&[bool]>) -> Vec<u8> {
    let mut writer = Writer { terminal, out: Vec::new(), look: Look::default(), at: None, links: &now.links, graphics: false };
    let old = before.as_ref().map_or((None, None), |before| (before.title.clone(), before.path.clone()));
    let mut blank;
    let same_size = before.filter(|before| (before.w, before.h) == (now.w, now.h));
    let is_known = same_size.is_some();
    // What is not known is not what it should be.
    let differs = |is_other: fn(&Screen, &Screen) -> bool| same_size.as_ref().is_none_or(|before| is_other(before, now));
    let old_cursor = same_size.as_ref().and_then(|before| before.cursor);
    let (new_mouse, new_pastes, new_shape) = (differs(|a, b| a.mouse != b.mouse), differs(|a, b| a.pastes != b.pastes), differs(|a, b| a.shape != b.shape));
    let new_colour = differs(|a, b| a.cursor_colour != b.cursor_colour);
    let shown = match same_size {
        Some(before) => before,
        None => {
            blank = Screen::new(now.w, now.h);
            writer.text("\x1b[r\x1b[m\x1b[H\x1b[2J");
            writer.at = Some((0, 0));
            &mut blank
        }
    };
    let start = writer.out.len();
    let mut changed: Vec<bool> = (0..now.h).map(|y| rows.is_none_or(|rows| rows[y]) && shown.row(y) != now.row(y)).collect();
    // A picture does not move with the rows of all terminals.
    let moves = is_known && shown.pictures.is_empty() && now.pictures.is_empty();
    if let Some((top, bottom, by)) = moves.then(|| moved(shown, now, &changed)).flatten() {
        changed[top..=bottom].fill(true);
        let w = now.w;
        let count = by.unsigned_abs();
        writer.text(&format!("\x1b[{};{}r\x1b[{count}{}\x1b[r", top + 1, bottom + 1, if by > 0 { 'S' } else { 'T' }));
        writer.at = None;
        let empty = Glyph::space(Look::default());
        if by > 0 {
            shown.cells.copy_within((top + count) * w..(bottom + 1) * w, top * w);
            shown.cells[(bottom + 1 - count) * w..(bottom + 1) * w].fill(empty);
        } else {
            shown.cells.copy_within(top * w..(bottom + 1 - count) * w, (top + count) * w);
            shown.cells[top * w..(top + count) * w].fill(empty);
        }
    }
    for y in 0..now.h {
        let (from, to) = (shown.row(y), now.row(y));
        if !changed[y] { continue; }
        // The rest of a row in one look is erased at once.
        let last = to[now.w - 1];
        let same = |glyph: &Glyph| glyph.ch == ' ' && glyph.width == 1 && glyph.look == last.look;
        let plain = last.look.attrs == 0 && last.look.link == 0 && last.look.line == Colour::Default
            && (last.look.bg == Colour::Default || terminal.erases_with_color);
        let tail = if plain && same(&last) { to.iter().rposition(|glyph| !same(glyph)).map_or(0, |at| at + 1) } else { now.w };
        let erases = now.w - tail > 4 && from[tail..] != to[tail..];
        let mut x = 0;
        while x < now.w {
            if erases && x >= tail {
                writer.go(tail, y);
                writer.wear(&last.look);
                writer.text("\x1b[K");
                break;
            }
            if from[x] == to[x] && !(to[x].width == 2 && from.get(x + 1) != to.get(x + 1)) { x += 1; continue; }
            // Both halves of a wide character are written together.
            let first = if to[x].width == 0 && x > 0 { x - 1 } else { x };
            // Going a short way over what is there already costs more than writing it.
            let begin = match writer.at {
                Some((at, row)) if row == y && at < first && first - at < 4 && to[at].width != 0 && !to[at..first].iter().any(|glyph| now.pictures.contains_key(&glyph.look.link)) => at,
                _ => first,
            };
            writer.go(begin, y);
            let mut next = begin;
            let mut sure = true;
            while next <= x {
                let glyph = to[next];
                if glyph.width != 0 { writer.glyph(&glyph); }
                next += usize::from(glyph.width.max(1));
                // Terminals do not agree on how wide these are.
                sure = glyph.marks[0] == '\0' || !libvt::widens(&glyph.marks);
            }
            writer.at = if next >= now.w || !sure { None } else { Some((next, y)) };
            x = next;
        }
    }
    if writer.graphics { writer.text("\x1b(B"); }
    if !now.pictures.is_empty() { draw_pictures(&mut writer, shown, now); }
    let drew = writer.out.len() > start;
    writer.wear(&Look::default());
    if now.title != old.0 && terminal.can(TITLE) {
        if let Some(title) = &now.title { writer.text(&format!("\x1b]0;{}\x07", title.replace(|c: char| c.is_control(), ""))); }
    }
    if now.path != old.1 && terminal.can(PATH) {
        if let Some(path) = &now.path { writer.text(&format!("\x1b]7;{}\x07", path.replace(|c: char| c.is_control(), ""))); }
    }
    if !is_known { writer.out.extend_from_slice(&terminal.key_modes()); }
    if new_pastes && terminal.can(PASTE) { writer.text(if now.pastes { "\x1b[?2004h" } else { "\x1b[?2004l" }); }
    if new_mouse && terminal.can(MOUSE) {
        writer.text("\x1b[?1006l\x1b[?1000l\x1b[?1002l\x1b[?1003l");
        match now.mouse {
            0 => {}
            1003 => writer.text("\x1b[?1000h\x1b[?1002h\x1b[?1003h\x1b[?1006h"),
            1002 => writer.text("\x1b[?1000h\x1b[?1002h\x1b[?1006h"),
            _ => writer.text("\x1b[?1000h\x1b[?1006h"),
        }
    }
    if new_shape && terminal.can(CURSOR_STYLE) { writer.text(&format!("\x1b[{} q", now.shape)); }
    if new_colour && terminal.can(CURSOR_COLOUR) {
        match now.cursor_colour {
            Some(colour) => writer.text(&format!("\x1b]12;rgb:{:02x}/{:02x}/{:02x}\x07", colour >> 16, colour >> 8 & 255, colour & 255)),
            None => writer.text("\x1b]112\x07"),
        }
    }
    if let Some((x, y)) = now.cursor {
        if writer.at != Some((x, y)) || drew { writer.at = None; writer.go(x, y); }
    }
    // The cursor does not run about while the screen changes.
    let mut out = Vec::with_capacity(writer.out.len() + 32);
    let sync = terminal.can(SYNC) && drew;
    if sync { out.extend_from_slice(b"\x1b[?2026h"); }
    if !is_known || old_cursor.is_some() && (drew || now.cursor.is_none()) { out.extend_from_slice(b"\x1b[?25l"); }
    out.append(&mut writer.out);
    if now.cursor.is_some() && (drew || old_cursor.is_none()) { out.extend_from_slice(b"\x1b[?25h"); }
    if sync { out.extend_from_slice(b"\x1b[?2026l"); }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_covers_half_of_a_wide_character_leaves_a_space() {
        let look = Look { bg: Colour::Basic(4), ..Look::default() };
        let wide: Vec<Glyph> = Glyph::of('漢', look).collect();
        let bar = Glyph::new('|', Look::default());
        for (at, left) in [(1, 0), (0, 1)] {
            let mut screens = [Screen::new(2, 1), Screen::new(2, 1)];
            for screen in &mut screens { screen.put(0, 0, 2, &wide); }
            screens[0].put(at, 0, 2, &[bar]);
            screens[1].fill(at, 0, 1, 1, bar);
            for screen in screens { assert_eq!((screen.cells[at], screen.cells[left]), (bar, Glyph::space(look))); }
        }
        let mut screen = Screen::new(3, 1);
        screen.put(0, 0, 3, &wide[1..]);
        screen.put(2, 0, 3, &wide);
        assert!(screen.cells.iter().all(|glyph| glyph.width == 1));
    }

    #[test]
    fn a_picture_is_drawn_when_its_cells_are_written() {
        let terminal = Terminal { has: SIXEL, utf8: true, ..Terminal::default() };
        let picture = Arc::new(Picture::new(b"q#1!20~-!20~", (2, 2), (10, 6)).unwrap());
        let mut with = Screen::new(9, 4);
        for row in 0..2 {
            with.pictures.insert(7 + row, Piece { picture: picture.clone(), row: row as usize, cell: (10, 6) });
            with.fill(3, row as usize, 2, 1, Glyph::space(Look { link: 7 + row, ..Look::default() }));
        }
        let bytes = |before: &Screen, now: &Screen| String::from_utf8(update(&terminal, Some(&mut before.clone()), now, None)).unwrap();
        assert!(bytes(&Screen::new(9, 4), &with).contains("\x1b[1;4H\x1bP0;1q\"1;1;20;12#0;2;20;20;80!20~-#0!20~\x1b\\"));
        // Text beside it changes nothing in it, but text over one of its rows takes that away until it is gone.
        let x = Glyph::new('x', Look::default());
        let (mut beside, mut over) = (with.clone(), with.clone());
        for at in [2, 5] { beside.put(at, 0, 9, &[x]); }
        assert_eq!(bytes(&with, &beside).matches(['P', 'x']).collect::<String>(), "xx");
        assert!(!bytes(&with, &beside).contains("    "));
        over.put(4, 1, 9, &[x]);
        assert!(!bytes(&with, &over).contains("\x1bP"));
        assert!(bytes(&over, &with).contains("\x1b[2;4H\x1bP0;1q\"1;1;20;6#0;2;20;20;80!20~\x1b\\"));
    }

    /// A terminal that is drawn again whole can have any mode set, and so each one comes, wanted or not.
    #[test]
    fn a_terminal_of_which_nothing_is_known_gets_all_modes() {
        let terminal = Terminal { has: MOUSE | PASTE | CURSOR_STYLE | CURSOR_COLOUR | FOCUS, utf8: true, ..Terminal::default() };
        let plain = Screen::new(10, 2);
        let wants = Screen { mouse: 1002, pastes: true, shape: 5, cursor: Some((0, 0)), ..Screen::new(10, 2) };
        let has = |bytes: &[u8], wanted: &[&str]| { let text = String::from_utf8_lossy(bytes); for mode in wanted { assert!(text.contains(mode), "{mode:?} in {text:?}"); } };
        for before in [None, Some(Screen { w: 5, cells: Vec::new(), ..wants.clone() }), Some(Screen::new(5, 2))] {
            has(&update(&terminal, before.clone().as_mut(), &plain, None), &["\x1b[?1h", "\x1b=", "\x1b[?1000l", "\x1b[?1002l", "\x1b[?1003l", "\x1b[?2004l", "\x1b[?1004l", "\x1b[0 q", "\x1b]112", "\x1b[?25l"]);
            has(&update(&terminal, before.clone().as_mut(), &wants, None), &["\x1b[?1h", "\x1b=", "\x1b[?1002h", "\x1b[?1006h", "\x1b[?2004h", "\x1b[5 q", "\x1b[?25h"]);
        }
        // What is known comes only when it changes.
        assert_eq!(update(&terminal, Some(&mut plain.clone()), &plain, None), b"");
        assert_eq!(update(&terminal, Some(&mut plain.clone()), &Screen { pastes: true, ..plain.clone() }, None), b"\x1b[?2004h");
    }
}
