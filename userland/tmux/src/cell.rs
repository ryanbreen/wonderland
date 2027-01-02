//! The styles of options and formats, beside what is in one place of the screen.
pub use bu_mux::cell::*;

#[rustfmt::skip]
const ATTRIBUTES: [(&str, u16); 15] = [
    ("acs", ACS), ("bright", BOLD), ("bold", BOLD), ("dim", DIM), ("underscore", UNDERSCORE), ("blink", BLINK), ("reverse", REVERSE),
    ("hidden", HIDDEN), ("italics", ITALICS), ("strikethrough", STRIKE), ("double-underscore", DOUBLE), ("curly-underscore", CURLY),
    ("dotted-underscore", DOTTED), ("dashed-underscore", DASHED), ("overline", OVERLINE),
];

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
    pub fn of(look: Look) -> Self {
        Self {
            look,
            ..Self::default()
        }
    }

    /// Change it as a text says. The colors and attributes of `base` are the default ones.
    /// Nothing changes if the text is no style.
    pub fn apply(&mut self, text: &str, base: &Look) -> Option<()> {
        let mut new = Self {
            push: Push::No,
            ..self.clone()
        };
        for word in text.split([' ', ',', '\n']).filter(|word| !word.is_empty()) {
            let lower = word.to_ascii_lowercase();
            match &lower[..] {
                "default" => {
                    new.look = Look {
                        link: new.look.link,
                        ..*base
                    }
                }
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
                            if bit & LINES != 0 {
                                new.look.attrs &= !LINES;
                            }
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
        let or = |colour: Colour, base: Colour| {
            if colour == Colour::Default {
                base
            } else {
                colour
            }
        };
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
                let (kind, id) = value
                    .split_once('|')
                    .map_or((value, None), |(kind, id)| (kind, Some(id)));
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
        let bit = if name == "underline" {
            UNDERSCORE
        } else {
            ATTRIBUTES.iter().find(|(known, _)| *known == name)?.1
        };
        Some(bits | bit)
    })
}

/// The style of a text, or the usual one if it is none.
pub fn style(text: &str) -> Style {
    let mut style = Style::default();
    let _ = style.apply(text, &Look::default());
    style
}
