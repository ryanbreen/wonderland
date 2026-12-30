//! What a character looks like on a typesetter: its font, size, and color
//! (groff(7), "Fonts", "Type sizes", and "Colors").
use super::{
    faces::{self, face, scaled, Metric, NAMELESS},
    input::Item,
    layout::Glyph,
    Device, Font, Node, Troff, POINT,
};
use std::{collections::HashMap, rc::Rc};

/// What is at a mounting position.
#[derive(Clone, Debug)]
pub(crate) enum Mount {
    /// A style, which makes a font with the family.
    Style(Rc<str>),
    /// A font by its number, under a name.
    Face(Rc<str>, u16),
}

impl Mount {
    pub fn name(&self) -> &Rc<str> {
        match self {
            Self::Style(name) | Self::Face(name, _) => name,
        }
    }
}

/// The most positions that a document can mount fonts at.
const POSITIONS: usize = 10_000;

pub(crate) fn mounts(device: Device) -> Vec<Option<Mount>> {
    let list = match device {
        Device::Ps => faces::PS,
        Device::Pdf | Device::Html => faces::PDF,
        _ => return vec![],
    };
    let styles = ["R", "I", "B", "BI"].map(|s| Some(Mount::Style(s.into())));
    let fonts = list
        .iter()
        .map(|&name| Some(Mount::Face(name.into(), faces::find(name)?)));
    [None].into_iter().chain(styles).chain(fonts).collect()
}

/// A color in one of the ways of `.defcolor`, from 0 to 65535.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Paint {
    Rgb([u16; 3]),
    Cmy([u16; 3]),
    Cmyk([u16; 4]),
    Gray(u16),
}

#[derive(Debug, Default)]
pub(crate) struct Palette {
    names: HashMap<String, u16>,
    colors: Vec<(String, Paint)>,
}

const TERMINAL: [&str; 8] = [
    "black", "red", "green", "yellow", "blue", "magenta", "cyan", "white",
];

impl Palette {
    pub fn new(device: Device) -> Self {
        let mut palette = Self::default();
        if !device.typesets() {
            for (i, name) in TERMINAL.into_iter().enumerate() {
                let part = |bit: usize| if i & bit != 0 { u16::MAX } else { 0 };
                palette.define(name, Paint::Rgb([part(1), part(2), part(4)]));
            }
            return palette;
        }
        for line in include_str!("../../data/colors.txt").lines() {
            let Some((name, value)) = line.split_once(' ').filter(|_| !line.starts_with('#')) else {
                continue;
            };
            let value = u32::from_str_radix(value, 16).unwrap_or(0);
            let part = |shift: u32| (value >> shift & 255) as u16 * 257;
            palette.define(name, Paint::Rgb([part(16), part(8), part(0)]));
        }
        for n in 0..=100 {
            // These two round down.
            let odd = u16::from(n != 50 && n != 90);
            let part = (n * 255 + 50 * odd) / 100 * 257;
            for name in ["gray", "grey"] {
                palette.define(&format!("{name}{n}"), Paint::Rgb([part; 3]));
            }
        }
        palette
    }

    fn define(&mut self, name: &str, paint: Paint) {
        let Ok(next) = u16::try_from(self.colors.len()) else {
            return;
        };
        self.names.insert(name.to_owned(), next);
        self.colors.push((name.to_owned(), paint));
    }

    pub fn find(&self, name: &str) -> Option<u16> {
        self.names.get(name).copied()
    }

    pub fn name(&self, color: Option<u16>) -> &str {
        color.map_or("", |i| &self.colors[i as usize].0)
    }

    pub fn paint(&self, color: u16) -> Paint {
        self.colors[color as usize].1
    }
}

/// The font and the size of an environment.
#[derive(Clone, Debug)]
pub(crate) struct Look {
    fonts: [Font; 3],
    families: [Rc<str>; 2],
    sizes: [i64; 2],
    height: i32,
    slant: i32,
    spaces: [i64; 2],
}

/// Characters defined for when a font has no glyph, and the fonts to look in.
#[derive(Debug, Default)]
pub(crate) struct Fallbacks {
    /// `.fchar`, `.schar`, and, by the font's name, `.fschar`.
    pub first: HashMap<String, Vec<Item>>,
    pub last: HashMap<String, Vec<Item>>,
    pub fonts: HashMap<(String, String), Vec<Item>>,
    /// `.special`, and `.fspecial` by the font's name.
    pub special: Vec<String>,
    pub own: HashMap<String, Vec<String>>,
}

impl Troff<'_> {
    /// The font that a name stands for after `.ftr`.
    fn translated_font<'n>(&'n self, name: &'n str) -> &'n str {
        self.font_names.get(name).map_or(name, String::as_str)
    }

    /// The position of a font by its name, which is mounted if need be.
    pub(crate) fn mounted(&mut self, name: &str) -> Option<Font> {
        let name = self.translated_font(name).to_owned();
        let at = self
            .mounts
            .iter()
            .position(|m| matches!(m, Some(Mount::Face(n, _)) if **n == *name));
        if let Some(at) = at {
            return Some(Font(at as u16));
        }
        let number = faces::find(&name)?;
        let at = self.free_position();
        self.mount(at, Mount::Face(name.into(), number));
        Some(Font(at as u16))
    }

    pub(crate) fn free_position(&self) -> usize {
        let free = self.mounts.iter().skip(1).position(Option::is_none);
        free.map_or(self.mounts.len().max(1), |at| at + 1)
    }

    pub(crate) fn mount(&mut self, at: usize, mount: Mount) {
        if at >= POSITIONS {
            self.say(&format!("error: font position {at} is too large"));
            return;
        }
        if self.mounts.len() <= at {
            self.mounts.resize(at + 1, None);
        }
        self.mounts[at] = Some(mount);
        self.page.forget_font(at);
        self.settle();
    }

    /// The position of the font that a position's style makes with the family.
    pub(crate) fn resolved(&mut self, font: Font) -> Option<Font> {
        match self.mounts.get(font.0 as usize)?.as_ref()? {
            Mount::Face(..) => Some(font),
            Mount::Style(style) => {
                let name = format!("{}{style}", self.env.family);
                self.mounted(&name)
            }
        }
    }

    /// The font at a position that has one.
    pub(crate) fn face_at(&self, font: Font) -> &'static faces::Face {
        match self.mounts.get(font.0 as usize) {
            Some(Some(Mount::Face(_, number))) => face(*number),
            _ => face(0),
        }
    }

    /// Take over a change of the font, the family, or the size.
    pub(crate) fn settle(&mut self) {
        if self.dev.tty {
            return;
        }
        let font = if self.env.underline > 0 {
            self.mounts
                .iter()
                .position(|m| m.as_ref().is_some_and(|m| **m.name() == *self.underline_font))
                .map_or(self.env.font, |at| Font(at as u16))
        } else {
            self.env.font
        };
        if let Some(face) = self.resolved(font) {
            self.env.face = face;
        }
        let space = self.face_at(self.env.face).space * 10;
        let space = scaled(space, self.em());
        self.env.space = space * self.env.word_space / 12;
        self.env.sentence = space * self.env.sentence_space / 12;
    }

    /// The width of an em.
    pub(crate) fn em(&self) -> i64 {
        if self.dev.tty {
            return super::HORIZONTAL;
        }
        self.units(self.env.size)
    }

    /// A type size in basic units.
    pub(crate) fn units(&self, size: i64) -> i64 {
        (size * self.dev.inch + 36 * POINT) / (72 * POINT)
    }

    /// The width of an en, which a terminal's em is no wider than.
    pub(crate) fn en(&self) -> i64 {
        if self.dev.tty {
            super::HORIZONTAL
        } else {
            self.em() / 2
        }
    }

    pub(crate) fn set_size(&mut self, size: i64) {
        if self.dev.tty {
            return;
        }
        let size = size.clamp(1, 10_000 * POINT);
        self.env.previous_size = std::mem::replace(&mut self.env.size, size);
        self.settle();
    }

    pub(crate) fn set_family(&mut self, name: &str) {
        if self.dev.tty {
            return;
        }
        let next = if name.is_empty() {
            self.env.previous_family.clone()
        } else {
            name.into()
        };
        self.env.previous_family = std::mem::replace(&mut self.env.family, next);
        if faces::find(&format!("{}R", self.env.family)).is_none() {
            let family = self.env.family.clone();
            self.say(&format!("error: no font family named '{family}' exists"));
        }
        self.settle();
    }

    /// A typesetter's `\f` and `.ft`.
    pub(crate) fn select_face(&mut self, name: &str) {
        let numbered = !name.is_empty() && name.bytes().all(|b| b.is_ascii_digit());
        let font = if matches!(name, "" | "P") {
            Some(self.env.previous_font)
        } else if numbered {
            let at = name.parse().unwrap_or(0);
            let there = matches!(self.mounts.get(at), Some(Some(_)));
            there.then_some(Font(at as u16))
        } else {
            let name = if name == "I" && self.in_heading() {
                "BI"
            } else {
                name
            };
            let style = self
                .mounts
                .iter()
                .position(|m| matches!(m, Some(Mount::Style(n)) if **n == *name));
            match style {
                Some(at) => Some(Font(at as u16)),
                None => self.mounted(name),
            }
        };
        match font {
            Some(font) => {
                self.env.previous_font = std::mem::replace(&mut self.env.font, font);
                self.settle();
            }
            None if numbered => {
                self.warn("font", &format!("no font mounted at position {name}"));
            }
            None => {
                self.warn("font", &format!("cannot select font '{name}'"));
                self.env.previous_font = self.env.font;
            }
        }
    }

    /// What `\w` and the like put back after the text that they format.
    pub(crate) fn look(&self) -> Look {
        let env = &self.env;
        Look {
            fonts: [env.font, env.previous_font, env.face],
            families: [env.family.clone(), env.previous_family.clone()],
            sizes: [env.size, env.previous_size],
            height: env.height,
            slant: env.slant,
            spaces: [env.space, env.sentence],
        }
    }

    pub(crate) fn restore_look(&mut self, look: Look) {
        let env = &mut self.env;
        [env.font, env.previous_font, env.face] = look.fonts;
        if !self.dev.tty {
            [env.family, env.previous_family] = look.families;
            [env.size, env.previous_size] = look.sizes;
            (env.height, env.slant) = (look.height, look.slant);
            [env.space, env.sentence] = look.spaces;
        }
    }

    pub(crate) fn define_color(&mut self) {
        let name = self.word();
        self.define_named_color(&name);
    }

    /// Define a color from the scheme and the numbers that follow.
    pub(crate) fn define_named_color(&mut self, name: &str) {
        let scheme = self.word();
        let count = match scheme.as_str() {
            "rgb" | "cmy" => 3,
            "cmyk" => 4,
            "gray" | "grey" => 1,
            _ => {
                return self.say(&format!("error: unknown color space '{scheme}'"));
            }
        };
        if name == "default" {
            return self.say("error: default color cannot be redefined");
        }
        let mut parts = [0_u16; 4];
        self.skip_spaces();
        if self.tok == super::Tok::Char('#') {
            let digits = self.word();
            let (digits, wide) = match digits.strip_prefix("##") {
                Some(digits) => (digits, 4),
                None => (&digits[1..], 2),
            };
            if digits.len() != wide * count || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
                return self.say("error: expected as many hexadecimal digits as the color needs");
            }
            for (part, digits) in parts.iter_mut().zip(digits.as_bytes().chunks(wide)) {
                let digits = std::str::from_utf8(digits).unwrap_or("0");
                let value = u16::from_str_radix(digits, 16).unwrap_or(0);
                *part = if wide == 2 { value * 257 } else { value };
            }
        } else {
            for part in parts.iter_mut().take(count) {
                self.skip_spaces();
                let Some(value) = self.number('f') else {
                    return;
                };
                *part = value.clamp(0, i64::from(u16::MAX)) as u16;
            }
        }
        let [a, b, c, _] = parts;
        self.palette.define(
            name,
            match scheme.as_str() {
                "rgb" => Paint::Rgb([a, b, c]),
                "cmy" => Paint::Cmy([a, b, c]),
                "cmyk" => Paint::Cmyk(parts),
                _ => Paint::Gray(a),
            },
        );
    }

    /// A glyph of the current font, or of one that stands in for it.
    pub(crate) fn typeset(&mut self, name: &str) -> Option<Node> {
        let code = self.meaning(name);
        self.set_glyph(name, name, code)
    }

    /// The character that a special one is for hyphenation and sentences.
    fn meaning(&self, name: &str) -> char {
        match name {
            "hy" => '-',
            "\\-" => '−',
            "em" => '—',
            "aq" | "dq" => ' ',
            _ => self
                .unicode(name)
                .and_then(|text| text.chars().next())
                .unwrap_or(' '),
        }
    }

    pub(crate) fn typeset_char(&mut self, c: char) -> Option<Node> {
        match c {
            '\x08' => return Some(Node::Motion(-self.env.space)),
            '\'' => return self.set_glyph("'", "cq", c),
            '"' => return self.set_glyph("\"", "dq", c),
            '\\' => return self.set_glyph("rs", "rs", c),
            '\u{ad}' => return None,
            _ => (),
        }
        if c.is_ascii_control() {
            let code = c as u32;
            self.warn("char", &format!("character with input code {code} not defined"));
            return None;
        }
        if c.is_ascii() {
            let name = c.encode_utf8(&mut [0; 4]).to_owned();
            return self.set_glyph(&name, &name, c);
        }
        self.set_glyph(&format!("u{:04X}", c as u32), "", c)
    }

    /// Set the glyph `name`, which the output calls `word`.
    fn set_glyph(&mut self, word: &str, name: &str, code: char) -> Option<Node> {
        self.characters_read += 1;
        let given = word;
        let known = faces::glyph_named(name);
        let (id, word) = match known {
            Some(id) => (Some(id), word.to_owned()),
            None => {
                let name = self.canonical(word);
                let id = name.as_deref().and_then(faces::glyph_named);
                (id, name.unwrap_or_else(|| word.to_owned()))
            }
        };
        let glyph = |troff: &Self, font: Font, id: u16, metric: Metric| {
            let mut style = troff.env.style();
            style.font = font;
            Node::Glyph(Glyph {
                text: word.as_str().into(),
                id,
                width: scaled(metric.width, troff.em()),
                style,
                code,
                linked: false,
            })
        };
        let here = self.env.face;
        if let Some((id, metric)) = id.and_then(|id| Some((id, self.face_at(here).metric(id)?))) {
            return Some(glyph(self, here, id, metric));
        }
        if let Some(text) = self.fallbacks.first.get(&word).cloned() {
            return Some(Node::Group(self.defined(&text)));
        }
        if let Some(nodes) = self.composed(&word) {
            return Some(Node::Group(nodes));
        }
        let own = self.face_at(here).name;
        let try_fonts = |troff: &mut Self, names: Vec<String>| {
            names.into_iter().find_map(|name| {
                let font = troff.mounted(&name)?;
                Some((font, id?, troff.face_at(font).metric(id?)?))
            })
        };
        let fonts = self.fallbacks.own.get(own).cloned().unwrap_or_default();
        if let Some((font, id, metric)) = try_fonts(self, fonts) {
            return Some(glyph(self, font, id, metric));
        }
        let key = (own.to_owned(), word.clone());
        if let Some(text) = self.fallbacks.fonts.get(&key).cloned() {
            return Some(Node::Group(self.defined(&text)));
        }
        let fonts = self.fallbacks.special.clone();
        if let Some((font, id, metric)) = try_fonts(self, fonts) {
            return Some(glyph(self, font, id, metric));
        }
        if let Some(text) = self.fallbacks.last.get(&word).cloned() {
            return Some(Node::Group(self.defined(&text)));
        }
        if let Some(id) = id {
            for (at, mount) in self.mounts.iter().enumerate() {
                if let Some(Mount::Face(_, number)) = mount {
                    let face = face(*number);
                    if let Some(metric) = face.metric(id).filter(|_| face.special()) {
                        return Some(glyph(self, Font(at as u16), id, metric));
                    }
                }
            }
        }
        if let Some(nodes) = self.accented(&word) {
            return Some(Node::Group(nodes));
        }
        if given.chars().count() == 1 {
            self.warn_undefined("char", "character", given);
        } else {
            self.warn_unknown(given);
        }
        None
    }

    /// `\N`: the glyph at a place in the font.
    pub(crate) fn numbered(&mut self, code: u32) -> Option<Node> {
        let metric = self.face_at(self.env.face).at(code)?;
        Some(Node::Glyph(Glyph {
            text: format!("\0{code}").into(),
            id: NAMELESS,
            width: scaled(metric.width, self.em()),
            style: self.env.style(),
            code: ' ',
            linked: false,
        }))
    }

    /// The measures of a glyph that is set already.
    pub(crate) fn metric_of(&self, glyph: &Glyph) -> Metric {
        let face = self.face_at(glyph.style.font);
        let metric = match glyph.text.strip_prefix('\0') {
            Some(code) => code.parse().ok().and_then(|code| face.at(code)),
            None => face.metric(glyph.id),
        };
        metric.unwrap_or_default()
    }

    /// The nodes of a defined character's text, for which the escape character is
    /// the usual one.
    pub(crate) fn defined(&mut self, text: &[Item]) -> Vec<Node> {
        let escape = self.escape.replace('\\');
        let translations = std::mem::take(&mut self.translations);
        let title = std::mem::take(&mut self.in_title);
        let nodes = self.nodes_of(text);
        self.in_title = title;
        self.translations = translations;
        self.escape = escape;
        nodes
    }

    /// Put a glyph after another: with one before it, it may join into a ligature,
    /// or stand nearer or further.
    pub(crate) fn joined(&mut self, glyph: &mut Glyph) -> i64 {
        let Some(Node::Glyph(last)) = self.env.partial.nodes.last() else {
            return 0;
        };
        if last.style != glyph.style || last.id == NAMELESS || glyph.id == NAMELESS {
            return 0;
        }
        let face = self.face_at(glyph.style.font);
        if self.ligatures && last.code == 'f' && matches!(glyph.code, 'i' | 'l') {
            let name = if glyph.code == 'i' { "fi" } else { "fl" };
            let id = faces::glyph_named(name);
            if let Some((id, metric)) = id.and_then(|id| Some((id, face.metric(id)?))) {
                let size = self.units(i64::from(glyph.style.size));
                glyph.width = scaled(metric.width, size);
                glyph.id = id;
                glyph.text = name.into();
                glyph.code = if glyph.code == 'i' { 'ﬁ' } else { 'ﬂ' };
                self.env.partial.width -= last.width;
                self.env.partial.nodes.pop();
                return 0;
            }
        }
        if !self.kerning {
            return 0;
        }
        scaled(face.kern(last.id, glyph.id), self.units(i64::from(glyph.style.size)))
    }
}
