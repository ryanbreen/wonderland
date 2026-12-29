//! What is in one place of the screen, and the styles of options and formats.
use libvt::{Color, Ink};
use std::fmt::{self, Display, Write};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Colour {
    /// What the pane, the window, or the terminal has anyway.
    #[default]
    Default,
    /// What the terminal has, whatever the window's style says.
    Terminal,
    /// The eight colors, and their bright forms from 8 on.
    Basic(u8),
    Indexed(u8),
    Rgb(u8, u8, u8),
}

const NAMES: [&str; 8] = ["black", "red", "green", "yellow", "blue", "magenta", "cyan", "white"];
/// The basic colors as `#{c:}` gives them.
const BASIC: [u32; 16] = [
    0x000000, 0x800000, 0x008000, 0x808000, 0x000080, 0x800080, 0x008080, 0xc0c0c0, 0x808080, 0xff0000, 0x00ff00, 0xffff00, 0x0000ff,
    0xff00ff, 0x00ffff, 0xffffff,
];

impl From<Ink> for Colour {
    fn from(ink: Ink) -> Self {
        match ink {
            Ink::Default => Self::Default,
            Ink::Basic(n) => Self::Basic(n),
            Ink::Indexed(n) => Self::Indexed(n),
            Ink::Fixed(Color { r, g, b }) => Self::Rgb(r, g, b),
        }
    }
}

impl Colour {
    pub fn ink(self) -> Ink {
        match self {
            Self::Default | Self::Terminal => Ink::Default,
            Self::Basic(n) => Ink::Basic(n),
            Self::Indexed(n) => Ink::Indexed(n),
            Self::Rgb(r, g, b) => Ink::Fixed(Color { r, g, b }),
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        let name = text.to_ascii_lowercase();
        if let Some(hex) = name.strip_prefix('#') {
            let value = u32::from_str_radix(hex, 16).ok().filter(|_| hex.len() == 6 && !hex.starts_with('+'))?;
            return Some(Self::rgb(value));
        }
        if let Some(number) = name.strip_prefix("colour").or_else(|| name.strip_prefix("color")) {
            return number.parse().ok().filter(|_| !number.starts_with('+')).map(Self::Indexed);
        }
        let (bright, plain) = name.strip_prefix("bright").map_or((0, &name[..]), |plain| (8, plain));
        if let Some(at) = NAMES.iter().position(|&known| known == plain) { return Some(Self::Basic(at as u8 + bright)); }
        match &name[..] {
            "default" => Some(Self::Default),
            "terminal" => Some(Self::Terminal),
            _ => match name.parse() {
                Ok(n @ 0..=7u8) => Some(Self::Basic(n)),
                Ok(n @ 90..=97) => Some(Self::Basic(n - 82)),
                _ => named(&name).map(Self::rgb),
            },
        }
    }

    const fn rgb(value: u32) -> Self { Self::Rgb((value >> 16) as u8, (value >> 8) as u8, value as u8) }

    /// Red, green, and blue, for `#{c:}` and for terminals with fewer colors.
    pub fn value(self) -> Option<u32> {
        match self {
            Self::Default | Self::Terminal => None,
            Self::Rgb(r, g, b) => Some(u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b)),
            Self::Basic(n) | Self::Indexed(n @ 0..=15) => BASIC.get(usize::from(n)).copied(),
            Self::Indexed(n @ 16..=231) => {
                let level = |n: u8| if n == 0 { 0 } else { u32::from(n) * 40 + 55 };
                let n = n - 16;
                Some(level(n / 36) << 16 | level(n / 6 % 6) << 8 | level(n % 6))
            }
            Self::Indexed(n) => Some((u32::from(n - 232) * 10 + 8) * 0x01_01_01),
        }
    }

    /// The nearest color for a terminal that has so many.
    pub fn within(self, colors: u32) -> Self {
        match self {
            Self::Rgb(r, g, b) if colors < 1 << 24 => Self::nearest(r, g, b).within(colors),
            Self::Indexed(n @ 0..=15) if colors < 256 => Self::Basic(n).within(colors),
            Self::Indexed(n) if colors < 256 => Self::hue(n).within(colors),
            Self::Basic(_) if colors < 8 => Self::Default,
            Self::Basic(n @ 8..) if colors < 16 => Self::Basic(n - 8),
            _ => self,
        }
    }

    fn nearest(r: u8, g: u8, b: u8) -> Self {
        let target = Self::Rgb(r, g, b).value().unwrap_or_default();
        let step = |c: u8| match c { 0..48 => 0, 48..115 => 1, _ => (c - 35) / 40 };
        let cube = Self::Indexed(16 + 36 * step(r) + 6 * step(g) + step(b));
        let mean = (u32::from(r) + u32::from(g) + u32::from(b)) / 3;
        let gray = Self::Indexed(232 + if mean > 238 { 23 } else { mean.saturating_sub(3) as u8 / 10 });
        let far = |colour: Self| distance(target, colour.value().unwrap_or_default());
        if far(gray) < far(cube) { gray } else { cube }
    }

    /// What eight colors have for one of the 256: the strongest of its parts, and the lighter half of the grays as white.
    fn hue(n: u8) -> Self {
        let n = n.saturating_sub(16);
        let parts = [n / 36, n / 6 % 6, n % 6];
        let most = parts.into_iter().max().unwrap_or(0);
        Self::Basic(match n {
            216.. => if n >= 228 { 7 } else { 0 },
            _ if parts == [most; 3] => if most >= 3 { 7 } else { 0 },
            _ => parts.iter().zip([1, 2, 4]).filter(|(part, _)| **part == most).map(|(_, bit)| bit).sum(),
        })
    }
}

fn distance(a: u32, b: u32) -> i32 {
    [16, 8, 0].iter().map(|at| ((a >> at & 255) as i32 - (b >> at & 255) as i32).pow(2)).sum()
}

/// A color that a program names as X does, where the eight names are the pure colors.
pub fn named_by_program(name: &str) -> Option<u32> {
    let pure = NAMES.iter().position(|&known| known == name).map(|at| [1, 2, 4].iter().zip([0xff0000, 0xff00, 0xff]).map(|(bit, part)| if at & bit != 0 { part } else { 0 }).sum());
    pure.or_else(|| named(name))
}

/// The names of colors from W3C's CSS Color, and the hundred grays that X11 has.
fn named(name: &str) -> Option<u32> {
    if let Some(level) = name.strip_prefix("gray").or_else(|| name.strip_prefix("grey")) {
        if let Ok(level @ 0..=100u32) = level.parse() { return Some((level * 255 + 50) / 100 * 0x01_01_01); }
    }
    let at = CSS.binary_search_by_key(&name, |&(known, _)| known).ok()?;
    Some(CSS[at].1)
}

#[rustfmt::skip]
const CSS: &[(&str, u32)] = &[
    ("aliceblue", 0xf0f8ff), ("antiquewhite", 0xfaebd7), ("aqua", 0x00ffff), ("aquamarine", 0x7fffd4), ("azure", 0xf0ffff),
    ("beige", 0xf5f5dc), ("bisque", 0xffe4c4), ("blanchedalmond", 0xffebcd), ("blueviolet", 0x8a2be2), ("brown", 0xa52a2a),
    ("burlywood", 0xdeb887), ("cadetblue", 0x5f9ea0), ("chartreuse", 0x7fff00), ("chocolate", 0xd2691e), ("coral", 0xff7f50),
    ("cornflowerblue", 0x6495ed), ("cornsilk", 0xfff8dc), ("crimson", 0xdc143c), ("darkblue", 0x00008b), ("darkcyan", 0x008b8b),
    ("darkgoldenrod", 0xb8860b), ("darkgray", 0xa9a9a9), ("darkgreen", 0x006400), ("darkgrey", 0xa9a9a9), ("darkkhaki", 0xbdb76b),
    ("darkmagenta", 0x8b008b), ("darkolivegreen", 0x556b2f), ("darkorange", 0xff8c00), ("darkorchid", 0x9932cc), ("darkred", 0x8b0000),
    ("darksalmon", 0xe9967a), ("darkseagreen", 0x8fbc8f), ("darkslateblue", 0x483d8b), ("darkslategray", 0x2f4f4f),
    ("darkslategrey", 0x2f4f4f), ("darkturquoise", 0x00ced1), ("darkviolet", 0x9400d3), ("deeppink", 0xff1493), ("deepskyblue", 0x00bfff),
    ("dimgray", 0x696969), ("dimgrey", 0x696969), ("dodgerblue", 0x1e90ff), ("firebrick", 0xb22222), ("floralwhite", 0xfffaf0),
    ("forestgreen", 0x228b22), ("fuchsia", 0xff00ff), ("gainsboro", 0xdcdcdc), ("ghostwhite", 0xf8f8ff), ("gold", 0xffd700),
    ("goldenrod", 0xdaa520), ("gray", 0xbebebe), ("greenyellow", 0xadff2f), ("grey", 0xbebebe), ("honeydew", 0xf0fff0),
    ("hotpink", 0xff69b4), ("indianred", 0xcd5c5c), ("indigo", 0x4b0082), ("ivory", 0xfffff0), ("khaki", 0xf0e68c),
    ("lavender", 0xe6e6fa), ("lavenderblush", 0xfff0f5), ("lawngreen", 0x7cfc00), ("lemonchiffon", 0xfffacd), ("lightblue", 0xadd8e6),
    ("lightcoral", 0xf08080), ("lightcyan", 0xe0ffff), ("lightgoldenrodyellow", 0xfafad2), ("lightgray", 0xd3d3d3),
    ("lightgreen", 0x90ee90), ("lightgrey", 0xd3d3d3), ("lightpink", 0xffb6c1), ("lightsalmon", 0xffa07a), ("lightseagreen", 0x20b2aa),
    ("lightskyblue", 0x87cefa), ("lightslategray", 0x778899), ("lightslategrey", 0x778899), ("lightsteelblue", 0xb0c4de),
    ("lightyellow", 0xffffe0), ("lime", 0x00ff00), ("limegreen", 0x32cd32), ("linen", 0xfaf0e6), ("maroon", 0xb03060),
    ("mediumaquamarine", 0x66cdaa), ("mediumblue", 0x0000cd), ("mediumorchid", 0xba55d3), ("mediumpurple", 0x9370db),
    ("mediumseagreen", 0x3cb371), ("mediumslateblue", 0x7b68ee), ("mediumspringgreen", 0x00fa9a), ("mediumturquoise", 0x48d1cc),
    ("mediumvioletred", 0xc71585), ("midnightblue", 0x191970), ("mintcream", 0xf5fffa), ("mistyrose", 0xffe4e1), ("moccasin", 0xffe4b5),
    ("navajowhite", 0xffdead), ("navy", 0x000080), ("oldlace", 0xfdf5e6), ("olive", 0x808000), ("olivedrab", 0x6b8e23),
    ("orange", 0xffa500), ("orangered", 0xff4500), ("orchid", 0xda70d6), ("palegoldenrod", 0xeee8aa), ("palegreen", 0x98fb98),
    ("paleturquoise", 0xafeeee), ("palevioletred", 0xdb7093), ("papayawhip", 0xffefd5), ("peachpuff", 0xffdab9), ("peru", 0xcd853f),
    ("pink", 0xffc0cb), ("plum", 0xdda0dd), ("powderblue", 0xb0e0e6), ("purple", 0xa020f0), ("rebeccapurple", 0x663399),
    ("rosybrown", 0xbc8f8f), ("royalblue", 0x4169e1), ("saddlebrown", 0x8b4513), ("salmon", 0xfa8072), ("sandybrown", 0xf4a460),
    ("seagreen", 0x2e8b57), ("seashell", 0xfff5ee), ("sienna", 0xa0522d), ("silver", 0xc0c0c0), ("skyblue", 0x87ceeb),
    ("slateblue", 0x6a5acd), ("slategray", 0x708090), ("slategrey", 0x708090), ("snow", 0xfffafa), ("springgreen", 0x00ff7f),
    ("steelblue", 0x4682b4), ("tan", 0xd2b48c), ("teal", 0x008080), ("thistle", 0xd8bfd8), ("tomato", 0xff6347), ("turquoise", 0x40e0d0),
    ("violet", 0xee82ee), ("wheat", 0xf5deb3), ("whitesmoke", 0xf5f5f5), ("yellowgreen", 0x9acd32),
];

pub const BOLD: u16 = 1;
pub const DIM: u16 = 2;
pub const UNDERSCORE: u16 = 4;
pub const BLINK: u16 = 8;
pub const REVERSE: u16 = 16;
pub const HIDDEN: u16 = 32;
pub const ITALICS: u16 = 64;
pub const OVERLINE: u16 = 128;
pub const STRIKE: u16 = 256;
pub const DOUBLE: u16 = 512;
pub const CURLY: u16 = 1024;
pub const DOTTED: u16 = 2048;
pub const DASHED: u16 = 4096;
/// Letters stand for the graphics of lines (the alternate character set).
pub const ACS: u16 = 8192;
/// The kinds of underlines, of which a text has one.
pub const LINES: u16 = UNDERSCORE | DOUBLE | CURLY | DOTTED | DASHED;

#[rustfmt::skip]
const ATTRIBUTES: [(&str, u16); 15] = [
    ("acs", ACS), ("bright", BOLD), ("bold", BOLD), ("dim", DIM), ("underscore", UNDERSCORE), ("blink", BLINK), ("reverse", REVERSE),
    ("hidden", HIDDEN), ("italics", ITALICS), ("strikethrough", STRIKE), ("double-underscore", DOUBLE), ("curly-underscore", CURLY),
    ("dotted-underscore", DOTTED), ("dashed-underscore", DASHED), ("overline", OVERLINE),
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Look {
    pub fg: Colour,
    pub bg: Colour,
    /// The color of the underline.
    pub line: Colour,
    pub attrs: u16,
    /// A link of the pane that the text came from.
    pub link: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Glyph {
    pub ch: char,
    pub marks: [char; libvt::MARKS],
    /// 1, or 2 for a wide character, the second half of which follows with 0.
    pub width: u8,
    pub look: Look,
}

impl Glyph {
    pub const fn new(ch: char, look: Look) -> Self { Self { ch, marks: ['\0'; libvt::MARKS], width: 1, look } }
    pub const fn space(look: Look) -> Self { Self::new(' ', look) }

    pub fn push_to(&self, out: &mut String) {
        if self.width == 0 { return; }
        out.push(self.ch);
        out.extend(self.marks.iter().filter(|&&mark| mark != '\0'));
    }

    /// The glyphs for a character: one, or both halves of a wide one.
    pub fn of(ch: char, look: Look) -> impl Iterator<Item = Self> {
        let width = crate::text::columns(ch) as u8;
        let first = Self { width, ..Self::new(ch, look) };
        std::iter::once(first).chain((width == 2).then_some(Self { width: 0, ..Self::space(look) }))
    }
}

/// Whether a character goes on the last of these glyphs.
pub fn joins(glyphs: &[Glyph], ch: char) -> bool {
    if ch.is_ascii() { return false; }
    let Some(last) = glyphs.iter().rev().find(|glyph| glyph.width != 0) else { return false };
    let end = last.marks.iter().rev().find(|&&mark| mark != '\0').copied().unwrap_or(last.ch);
    crate::text::columns(ch) == 0 || libvt::joins(last.ch, end, ch) && last.marks.contains(&'\0')
}

/// Put a character after these glyphs, or on the last of them. Whether it is one of its own.
pub fn push(glyphs: &mut Vec<Glyph>, ch: char, look: Look) -> bool {
    if !joins(glyphs, ch) {
        let one = crate::text::columns(ch) != 0;
        if one { glyphs.extend(Glyph::of(ch, look)); }
        return one;
    }
    let mut widens = false;
    if let Some(last) = glyphs.iter_mut().rev().find(|glyph| glyph.width != 0) {
        if let Some(place) = last.marks.iter_mut().find(|mark| **mark == '\0') { *place = ch; }
        widens = last.width == 1 && libvt::widens(&last.marks);
        if widens { last.width = 2; }
    }
    if widens { glyphs.push(Glyph { width: 0, ..Glyph::space(look) }); }
    false
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Align {
    #[default]
    Default,
    Left,
    Centre,
    Right,
    Absolute,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum List {
    #[default]
    Off,
    On,
    Focus,
    LeftMarker,
    RightMarker,
}

/// What a click on this part of the status line is about.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Range {
    #[default]
    None,
    Left,
    Right,
    Pane(u32),
    Window(u32),
    Session(u32),
    User(String),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Push {
    #[default]
    No,
    Push,
    Pop,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Style {
    pub look: Look,
    pub ignore: bool,
    pub fill: Option<Colour>,
    pub align: Align,
    pub list: List,
    pub range: Range,
    pub push: Push,
}

impl Style {
    pub fn of(look: Look) -> Self { Self { look, ..Self::default() } }

    /// Change it as a text says. The colors and attributes of `base` are the default ones.
    /// Nothing changes if the text is no style.
    pub fn apply(&mut self, text: &str, base: &Look) -> Option<()> {
        let mut new = Self { push: Push::No, ..self.clone() };
        for word in text.split([' ', ',', '\n']).filter(|word| !word.is_empty()) {
            let lower = word.to_ascii_lowercase();
            match &lower[..] {
                "default" => new.look = Look { link: new.look.link, ..*base },
                "ignore" => new.ignore = true,
                "noignore" => new.ignore = false,
                "push-default" => new.push = Push::Push,
                "pop-default" => new.push = Push::Pop,
                "nolist" => new.list = List::Off,
                "norange" => new.range = Range::None,
                "noalign" => new.align = Align::Default,
                "none" => new.look.attrs = 0,
                _ => match lower.split_once('=') {
                    Some((name, _)) => new.set(name, &word[name.len() + 1..], base)?,
                    None => match lower.strip_prefix("no") {
                        Some(name) => new.look.attrs &= !attribute(name)?,
                        None => {
                            let bit = attribute(&lower)?;
                            if bit & LINES != 0 { new.look.attrs &= !LINES; }
                            new.look.attrs |= bit;
                        }
                    },
                },
            }
        }
        *self = new;
        Some(())
    }

    fn set(&mut self, name: &str, value: &str, base: &Look) -> Option<()> {
        let or = |colour: Colour, base: Colour| if colour == Colour::Default { base } else { colour };
        match name {
            "fg" => self.look.fg = or(Colour::parse(value)?, base.fg),
            "bg" => self.look.bg = or(Colour::parse(value)?, base.bg),
            "us" => self.look.line = or(Colour::parse(value)?, base.line),
            "fill" => self.fill = Some(Colour::parse(value)?),
            "align" => {
                self.align = match value {
                    "left" => Align::Left,
                    "centre" => Align::Centre,
                    "right" => Align::Right,
                    "absolute-centre" => Align::Absolute,
                    _ => return None,
                }
            }
            "list" => {
                self.list = match value {
                    "on" => List::On,
                    "focus" => List::Focus,
                    "left-marker" => List::LeftMarker,
                    "right-marker" => List::RightMarker,
                    _ => return None,
                }
            }
            "range" => {
                let (kind, id) = value.split_once('|').map_or((value, None), |(kind, id)| (kind, Some(id)));
                let id_after = |sign: char| id?.strip_prefix(sign)?.parse().ok();
                self.range = match (kind, id) {
                    ("left", None) => Range::Left,
                    ("right", None) => Range::Right,
                    ("pane", Some(_)) => Range::Pane(id_after('%')?),
                    ("window", Some(id)) => Range::Window(id.parse().ok()?),
                    ("session", Some(_)) => Range::Session(id_after('$')?),
                    ("user", Some(id)) => Range::User(id.to_owned()),
                    _ => return None,
                }
            }
            _ => return None,
        }
        Some(())
    }
}

/// The attributes for names with bars between them, as `bold|dim`.
fn attribute(names: &str) -> Option<u16> {
    names.split('|').try_fold(0, |bits, name| {
        let bit = if name == "underline" { UNDERSCORE } else { ATTRIBUTES.iter().find(|(known, _)| *known == name)?.1 };
        Some(bits | bit)
    })
}

/// The style of a text, or the usual one if it is none.
pub fn style(text: &str) -> Style {
    let mut style = Style::default();
    let _ = style.apply(text, &Look::default());
    style
}

impl Display for Colour {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Default => f.write_str("default"),
            Self::Terminal => f.write_str("terminal"),
            Self::Basic(n @ 0..=7) => f.write_str(NAMES[usize::from(n)]),
            Self::Basic(n) => write!(f, "bright{}", NAMES[usize::from(n - 8).min(7)]),
            Self::Indexed(n) => write!(f, "colour{n}"),
            Self::Rgb(r, g, b) => write!(f, "#{r:02x}{g:02x}{b:02x}"),
        }
    }
}

/// Put one text over another look: what it leaves open is as below.
pub fn over(look: Look, below: &Look) -> Look {
    let or = |colour: Colour, base: Colour| if colour == Colour::Default { base } else { colour };
    Look { fg: or(look.fg, below.fg), bg: or(look.bg, below.bg), ..look }
}

/// The control sequence that sets a look, as in `capture-pane -e` and for terminals that have it all.
pub fn sgr(look: &Look, before: &Look, out: &mut String) {
    let mut codes: Vec<String> = Vec::new();
    let gone = before.attrs & !look.attrs != 0
        || (before.fg != look.fg && look.fg == Colour::Default)
        || (before.bg != look.bg && look.bg == Colour::Default)
        || (before.line != look.line && look.line == Colour::Default);
    let before = if gone { codes.push("0".to_owned()); Look::default() } else { *before };
    let new = look.attrs & !before.attrs;
    for (bit, code) in SGR {
        if new & bit != 0 { codes.push(code.to_owned()); }
    }
    for (colour, old, base) in [(look.fg, before.fg, 30), (look.bg, before.bg, 40)] {
        if colour != old { colour_codes(colour, base, &mut codes); }
    }
    if look.line != before.line { colour_codes(look.line, 50, &mut codes); }
    if !codes.is_empty() { let _ = write!(out, "\x1b[{}m", codes.join(";")); }
}

#[rustfmt::skip]
pub const SGR: [(u16, &str); 13] = [
    (BOLD, "1"), (DIM, "2"), (ITALICS, "3"), (UNDERSCORE, "4"), (BLINK, "5"), (REVERSE, "7"), (HIDDEN, "8"), (STRIKE, "9"),
    (DOUBLE, "4:2"), (CURLY, "4:3"), (DOTTED, "4:4"), (DASHED, "4:5"), (OVERLINE, "53"),
];

pub fn colour_codes(colour: Colour, base: u8, codes: &mut Vec<String>) {
    codes.push(match colour {
        Colour::Default | Colour::Terminal => (base + 9).to_string(),
        Colour::Basic(n @ 0..=7) if base != 50 => (base + n).to_string(),
        Colour::Basic(n) if base != 50 => (base + n + 52).to_string(),
        Colour::Basic(n) | Colour::Indexed(n) if base != 50 => format!("{};5;{n}", base + 8),
        Colour::Basic(n) | Colour::Indexed(n) => format!("{}:5:{n}", base + 8),
        Colour::Rgb(r, g, b) if base != 50 => format!("{};2;{r};{g};{b}", base + 8),
        Colour::Rgb(r, g, b) => format!("{}:2::{r}:{g}:{b}", base + 8),
    });
}
