//! The terminal outside: what it can do, and the shortest way from what it shows to what it should show.
use crate::{
    cell::{self, Colour, Glyph, Look},
    keys::{Base, Key},
};
use bu_terminfo::{Capability, Entry};
use std::ffi::OsStr;

#[rustfmt::skip]
const FEATURES: [&str; 19] = [
    "256", "bpaste", "ccolour", "clipboard", "cstyle", "extkeys", "focus", "hyperlinks", "ignorefkeys", "margins", "mouse", "osc7",
    "overline", "rectfill", "RGB", "strikethrough", "sync", "title", "usstyle",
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
pub const STRIKE: u32 = feature("strikethrough");
pub const SYNC: u32 = feature("sync");
pub const TITLE: u32 = feature("title");
pub const LINES: u32 = feature("usstyle");

/// The features with these names, separated by commas or colons.
pub fn named(list: &str) -> u32 {
    let one = |name: &str| FEATURES.iter().position(|known| known.eq_ignore_ascii_case(name)).map_or(0, |at| 1 << at);
    list.split([',', ':']).fold(0, |all, name| all | one(name))
}

/// The parts of an entry that `show-messages -T` lists, in its order.
const PARTS: &str = include_str!("capabilities.txt");

/// What features stand for in an entry.
const BY_FEATURE: [(&str, &str, &str); 24] = [
    ("", "Dsbp", "\x1b[?2004l"), ("", "Enbp", "\x1b[?2004h"), ("", "Dsfcs", "\x1b[?1004l"), ("", "Enfcs", "\x1b[?1004h"), ("", "tsl", "\x1b]0;"), ("", "fsl", "\x07"),
    ("ccolour", "Cr", "\x1b]112\x07"), ("ccolour", "Cs", "\x1b]12;%p1%s\x07"), ("clipboard", "Ms", "\x1b]52;%p1%s;%p2%s\x07"),
    ("cstyle", "Se", "\x1b[2 q"), ("cstyle", "Ss", "\x1b[%p1%d q"), ("hyperlinks", "Hls", "\x1b]8;%?%p1%l%tid=%p1%s%;;%p2%s\x1b\\"),
    ("margins", "Clmg", "\x1b[s"), ("margins", "Cmg", "\x1b[%i%p1%d;%p2%ds"), ("margins", "Dsmg", "\x1b[?69l"), ("margins", "Enmg", "\x1b[?69h"),
    ("osc7", "Swd", "\x1b]7;"), ("overline", "Smol", "\x1b[53m"), ("rectfill", "Rect", ""), ("strikethrough", "smxx", "\x1b[9m"),
    ("sync", "Sync", "\x1b[?2026%?%p1%{1}%-%tl%eh%;"), ("usstyle", "ol", "\x1b[59m"), ("usstyle", "Smulx", "\x1b[4:%p1%dm"), ("usstyle", "Setulc1", "\x1b[58:5:%p1%dm"),
];
const BY_COLORS: [(&str, &str, &str); 5] = [
    ("256", "setab", "\x1b[%?%p1%{8}%<%t4%p1%d%e%p1%{16}%<%t10%p1%{8}%-%d%e48;5;%p1%d%;m"), ("256", "setaf", "\x1b[%?%p1%{8}%<%t3%p1%d%e%p1%{16}%<%t9%p1%{8}%-%d%e38;5;%p1%d%;m"),
    ("RGB", "setrgbb", "\x1b[48;2;%p1%d;%p2%d;%p3%dm"), ("RGB", "setrgbf", "\x1b[38;2;%p1%d;%p2%d;%p3%dm"),
    ("usstyle", "Setulc", "\x1b[58:2:%p1%{65536}%/%d:%p1%{256}%/%{255}%&%d:%p1%{255}%&%d%;m"),
];

/// Bytes with escapes for all that is not printed.
fn escaped(bytes: &[u8]) -> String {
    bytes.iter().map(|&byte| match byte {
        7 => "\\a".to_owned(),
        8 => "\\b".to_owned(),
        b'\t' => "\\t".to_owned(),
        b'\n' => "\\n".to_owned(),
        b'\r' => "\\r".to_owned(),
        b'\\' => "\\\\".to_owned(),
        b' '..=b'~' => char::from(byte).to_string(),
        _ => format!("\\{byte:03o}"),
    }).collect()
}

#[derive(Default)]
pub struct Terminal {
    entry: Option<Entry>,
    overrides: Vec<String>,
    pub has: u32,
    /// What someone or the terminal said that it has. What its entry in terminfo says is not among it.
    told: u32,
    pub colors: u32,
    /// What it answers when asked for its name (XTVERSION).
    pub kind: String,
    pub utf8: bool,
    /// Programs in panes hear of the focus.
    pub wants_focus: bool,
    /// Its colors of text and background, once it has told them.
    pub outside: [Option<libvt::Color>; 2],
    enter: Vec<u8>,
    leave: Vec<u8>,
    /// Whether an erased line has the color of the pen.
    erases_with_color: bool,
    italics: bool,
    dim: bool,
    known_keys: Vec<(Vec<u8>, Key)>,
}

/// The keys of an entry whose sequences are not the usual ones.
const KEYS: [(&str, Base); 24] = [
    ("kcuu1", Base::Up), ("kcud1", Base::Down), ("kcub1", Base::Left), ("kcuf1", Base::Right), ("khome", Base::Home), ("kend", Base::End),
    ("kich1", Base::Insert), ("kdch1", Base::Delete), ("knp", Base::NPage), ("kpp", Base::PPage), ("kcbt", Base::BTab), ("kf1", Base::F(1)),
    ("kf2", Base::F(2)), ("kf3", Base::F(3)), ("kf4", Base::F(4)), ("kf5", Base::F(5)), ("kf6", Base::F(6)), ("kf7", Base::F(7)),
    ("kf8", Base::F(8)), ("kf9", Base::F(9)), ("kf10", Base::F(10)), ("kf11", Base::F(11)), ("kf12", Base::F(12)), ("kbs", Base::BSpace),
];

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
        for (name, base) in KEYS {
            let Some(bytes) = text(name) else { continue };
            // What the decoder knows anyway is left to it. A single byte is told apart there too.
            if bytes.len() > 1 && !bytes.starts_with(b"\x1b[") && !bytes.starts_with(b"\x1bO") { own.known_keys.push((bytes, Key::new(base))); }
        }
        own.entry = Some(entry);
        own.overrides = overrides.to_vec();
        Ok(own)
    }

    /// All parts of its entry, with what features and options add to it, and its flags.
    pub fn parts(&self) -> (u32, String) {
        let own = |name: &str| self.overrides.iter().rev().find_map(|part| match part.strip_prefix(name)? {
            "" => Some(Some("")),
            "@" => Some(None),
            rest => rest.strip_prefix('=').map(Some),
        });
        let mut told = self.told;
        if ["Tc", "RGB"].iter().any(|name| own(name).flatten().is_some()) { told |= RGB; }
        if told & RGB != 0 { told |= COLORS_256; }
        let mut out = String::new();
        let mut automatic = true;
        for (at, name) in PARTS.split_whitespace().enumerate() {
            let entry = self.entry.as_ref().and_then(|entry| entry.capability(name.as_bytes()));
            let feature = BY_FEATURE.iter().chain(&BY_COLORS).find(|(feature, known, _)| *known == name && (feature.is_empty() || told & named(feature) != 0));
            let functions = name.strip_prefix("kf").is_some_and(|rest| rest.bytes().all(|byte| byte.is_ascii_digit()));
            let off = functions && told & named("ignorefkeys") != 0;
            let is_flag = matches!(name, "am" | "AX" | "bce" | "RGB" | "Tc" | "XT");
            let text = |bytes: &[u8]| format!("(string) {}", escaped(bytes));
            let value = match (own(name), &entry) {
                (Some(None), _) => None,
                (Some(Some(_)), _) if is_flag => Some("(flag) true".to_owned()),
                (Some(Some(value)), _) if matches!(name, "colors" | "U8") => Some(format!("(number) {}", value.parse().unwrap_or(0))),
                (Some(Some(value)), _) => Some(text(value.replace("\\E", "\x1b").as_bytes())),
                _ if name == "AX" && own("XT").flatten().is_some() => Some("(flag) true".to_owned()),
                (None, _) if feature.is_some() => feature.map(|(.., value)| text(value.as_bytes())),
                (None, Some(Capability::Text(Some(value)))) if !off => Some(text(value)),
                (None, Some(Capability::Number(Some(value)))) => Some(format!("(number) {value}")),
                (None, Some(Capability::Flag(true))) => Some("(flag) true".to_owned()),
                (None, Some(Capability::Flag(false))) if name == "bce" => Some("(flag) false".to_owned()),
                _ => None,
            };
            if name == "am" && value.is_none() { automatic = false; }
            out += &format!("{at:4}: {name}: {}\n", value.as_deref().unwrap_or("[missing]"));
        }
        let bits = [("256", 1), ("margins", 4), ("rectfill", 8), ("RGB", 16)];
        (bits.iter().filter(|(feature, _)| told & named(feature) != 0).fold(0x20 | if automatic { 0 } else { 2 }, |flags, (_, bit)| flags | bit), out)
    }

    pub fn can(&self, feature: u32) -> bool { self.has & feature != 0 }
    pub fn keys(&self) -> Vec<(Vec<u8>, Key)> { self.known_keys.clone() }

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
        out.extend_from_slice(b"\x1b[?1h\x1b=\x1b[H\x1b[2J");
        if self.can(PASTE) { out.extend_from_slice(b"\x1b[?2004h"); }
        if self.can(FOCUS) && self.wants_focus { out.extend_from_slice(b"\x1b[?1004h"); }
        if self.can(EXTENDED_KEYS) { out.extend_from_slice(b"\x1b[>4;2m"); }
        out
    }

    /// Questions, which are answered by those that know them. They come with the first screen, so that no answer
    /// reaches the shell of a client that leaves before it.
    pub fn questions(&self) -> &'static [u8] { if self.can(MOUSE) { b"\x1b[>c\x1b[>q\x1b]10;?\x1b\\\x1b]11;?\x1b\\" } else { b"" } }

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
    /// The addresses of links in it, by their numbers.
    pub links: std::collections::BTreeMap<u32, String>,
}

impl Screen {
    pub fn new(w: usize, h: usize) -> Self { Self { w, h, cells: vec![Glyph::space(Look::default()); w * h], ..Self::default() } }

    pub fn row(&self, y: usize) -> &[Glyph] { &self.cells[y * self.w..(y + 1) * self.w] }

    /// Put glyphs on a row, as many as fit up to a column.
    pub fn put(&mut self, x: usize, y: usize, end: usize, glyphs: &[Glyph]) {
        if y >= self.h || x >= self.w { return; }
        let room = end.min(self.w).saturating_sub(x);
        let count = glyphs.len().min(room);
        let at = y * self.w + x;
        self.cells[at..at + count].copy_from_slice(&glyphs[..count]);
        // Half of a wide character is a space.
        if count > 0 && self.cells[at + count - 1].width == 2 { self.cells[at + count - 1] = Glyph::space(glyphs[count - 1].look); }
    }

    pub fn fill(&mut self, x: usize, y: usize, w: usize, h: usize, glyph: Glyph) {
        for row in y..(y + h).min(self.h) {
            for column in x..(x + w).min(self.w) { self.cells[row * self.w + column] = glyph; }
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
        let line = if glyph.ch.is_ascii() || self.terminal.utf8 { None } else { graphic(glyph.ch) };
        if line.is_some() != self.graphics {
            self.graphics = line.is_some();
            self.text(if self.graphics { "\x1b(0" } else { "\x1b(B" });
        }
        if glyph.ch.is_ascii() || self.terminal.utf8 {
            for c in std::iter::once(glyph.ch).chain(glyph.marks.into_iter().filter(|&mark| mark != '\0')) {
                // Neither a byte that is no UTF-8 nor a control goes out: together they could be a command.
                let c = if c.is_control() { char::REPLACEMENT_CHARACTER } else { crate::text::seen(c) };
                self.out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
            }
        } else {
            for _ in 0..glyph.width { self.out.push(line.unwrap_or(b'_')); }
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

/// How far rows moved up (or down, if less than 0) between two screens, and from which row to which.
fn moved(before: &Screen, now: &Screen) -> Option<(usize, usize, isize)> {
    use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher, Hash, Hasher};
    let sum = |screen: &Screen, y: usize| {
        let mut hasher = BuildHasherDefault::<DefaultHasher>::default().build_hasher();
        for glyph in screen.row(y) { (glyph.ch, glyph.look.attrs).hash(&mut hasher); }
        hasher.finish()
    };
    let changed = |y: &usize| before.row(*y) != now.row(*y);
    let top = (0..now.h).find(changed)?;
    let bottom = (0..now.h).rev().find(changed)?;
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

/// The bytes that turn what the terminal shows into something else. Without `before`, nothing is known of it.
pub fn update(terminal: &Terminal, before: Option<&Screen>, now: &Screen) -> Vec<u8> {
    let mut writer = Writer { terminal, out: Vec::new(), look: Look::default(), at: None, links: &now.links, graphics: false };
    let blank;
    let same_size = before.filter(|before| (before.w, before.h) == (now.w, now.h));
    let mut shown = match same_size {
        Some(before) => before.clone(),
        None => {
            blank = Screen::new(now.w, now.h);
            writer.text("\x1b[r\x1b[m\x1b[H\x1b[2J");
            writer.at = Some((0, 0));
            blank
        }
    };
    let old_cursor = before.and_then(|before| before.cursor);
    let old = before.map_or((0, None, None, None, 0), |before| (before.shape, before.cursor_colour, before.title.clone(), before.path.clone(), before.mouse));
    let start = writer.out.len();
    if let Some((top, bottom, by)) = same_size.and_then(|_| moved(&shown, now)) {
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
        if from == to { continue; }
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
                Some((at, row)) if row == y && at < first && first - at < 4 && to[at].width != 0 => at,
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
    let drew = writer.out.len() > start;
    writer.wear(&Look::default());
    if now.title != old.2 && terminal.can(TITLE) {
        if let Some(title) = &now.title { writer.text(&format!("\x1b]0;{}\x07", title.replace(|c: char| c.is_control(), ""))); }
    }
    if now.path != old.3 && terminal.can(PATH) {
        if let Some(path) = &now.path { writer.text(&format!("\x1b]7;{}\x07", path.replace(|c: char| c.is_control(), ""))); }
    }
    if now.mouse != old.4 && terminal.can(MOUSE) {
        writer.text("\x1b[?1006l\x1b[?1000l\x1b[?1002l\x1b[?1003l");
        match now.mouse {
            0 => {}
            1003 => writer.text("\x1b[?1000h\x1b[?1002h\x1b[?1003h\x1b[?1006h"),
            1002 => writer.text("\x1b[?1000h\x1b[?1002h\x1b[?1006h"),
            _ => writer.text("\x1b[?1000h\x1b[?1006h"),
        }
    }
    if now.shape != old.0 && terminal.can(CURSOR_STYLE) { writer.text(&format!("\x1b[{} q", now.shape)); }
    if now.cursor_colour != old.1 && terminal.can(CURSOR_COLOUR) {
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
    if old_cursor.is_some() && (drew || now.cursor.is_none()) { out.extend_from_slice(b"\x1b[?25l"); }
    out.append(&mut writer.out);
    if now.cursor.is_some() && (drew || old_cursor.is_none()) { out.extend_from_slice(b"\x1b[?25h"); }
    if sync { out.extend_from_slice(b"\x1b[?2026l"); }
    out
}
