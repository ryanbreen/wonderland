//! Keys: their names, what a terminal sends for them, and what a program in a pane gets.
use libvt::TermEmu;
use std::fmt::{self, Display};

pub const META: u8 = 1;
pub const CTRL: u8 = 2;
pub const SHIFT: u8 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Act {
    Move,
    Down,
    Up,
    Drag,
    DragEnd,
    WheelUp,
    WheelDown,
    SecondClick,
    DoubleClick,
    TripleClick,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Spot {
    Pane,
    Status,
    StatusLeft,
    StatusRight,
    StatusDefault,
    Border,
}

/// A key without its modifiers. The order is that of the lists of keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Base {
    Char(char),
    Any,
    Mouse(Act, u8, Spot),
    BSpace,
    F(u8),
    Insert,
    Delete,
    Home,
    End,
    NPage,
    PPage,
    BTab,
    Up,
    Down,
    Left,
    Right,
    /// A key of the number pad: a digit, `/`, `*`, `-`, `+`, `.`, or `\r`.
    Pad(char),
    User(u16),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Key {
    pub mods: u8,
    pub base: Base,
}

#[rustfmt::skip]
const NAMES: &[(&str, Base)] = &[
    ("Enter", Base::Char('\r')), ("Escape", Base::Char('\x1b')), ("Tab", Base::Char('\t')), ("Space", Base::Char(' ')),
    ("Any", Base::Any), ("BSpace", Base::BSpace), ("IC", Base::Insert), ("DC", Base::Delete), ("Insert", Base::Insert),
    ("Delete", Base::Delete), ("Home", Base::Home), ("End", Base::End), ("NPage", Base::NPage), ("PageDown", Base::NPage),
    ("PgDn", Base::NPage), ("PPage", Base::PPage), ("PageUp", Base::PPage), ("PgUp", Base::PPage), ("BTab", Base::BTab),
    ("Up", Base::Up), ("Down", Base::Down), ("Left", Base::Left), ("Right", Base::Right), ("KPEnter", Base::Pad('\r')),
    ("KP/", Base::Pad('/')), ("KP*", Base::Pad('*')), ("KP-", Base::Pad('-')), ("KP+", Base::Pad('+')), ("KP.", Base::Pad('.')),
    ("KP0", Base::Pad('0')), ("KP1", Base::Pad('1')), ("KP2", Base::Pad('2')), ("KP3", Base::Pad('3')), ("KP4", Base::Pad('4')),
    ("KP5", Base::Pad('5')), ("KP6", Base::Pad('6')), ("KP7", Base::Pad('7')), ("KP8", Base::Pad('8')), ("KP9", Base::Pad('9')),
];
#[rustfmt::skip]
const ACTS: [(&str, Act); 9] = [
    ("MouseDown", Act::Down), ("MouseUp", Act::Up), ("MouseDragEnd", Act::DragEnd), ("MouseDrag", Act::Drag), ("WheelUp", Act::WheelUp),
    ("WheelDown", Act::WheelDown), ("SecondClick", Act::SecondClick), ("DoubleClick", Act::DoubleClick), ("TripleClick", Act::TripleClick),
];
#[rustfmt::skip]
const SPOTS: [(&str, Spot); 6] = [
    ("Pane", Spot::Pane), ("StatusLeft", Spot::StatusLeft), ("StatusRight", Spot::StatusRight), ("StatusDefault", Spot::StatusDefault),
    ("Status", Spot::Status), ("Border", Spot::Border),
];

fn mouse(name: &str) -> Option<Base> {
    let (rest, act) = ACTS
        .iter()
        .find_map(|&(known, act)| Some((name.strip_prefix(known)?, act)))?;
    let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let (button, spot) = rest.split_at(digits);
    let button = match act {
        Act::WheelUp | Act::WheelDown => 0,
        _ => button.parse().ok()?,
    };
    Some(Base::Mouse(
        act,
        button,
        SPOTS.iter().find(|(known, _)| *known == spot)?.1,
    ))
}

impl Key {
    pub const fn new(base: Base) -> Self {
        Self { mods: 0, base }
    }
    pub const fn char(c: char) -> Self {
        Self::new(Base::Char(c))
    }
    pub const fn ctrl(c: char) -> Self {
        Self {
            mods: CTRL,
            base: Base::Char(c),
        }
    }
    pub fn is_mouse(self) -> bool {
        matches!(self.base, Base::Mouse(..))
    }

    /// The key itself without modifiers, if it is a character that text can have.
    pub fn text(self) -> Option<char> {
        match self.base {
            Base::Char(c) if self.mods == 0 && !c.is_control() => Some(c),
            Base::Pad(c) if self.mods == 0 && c != '\r' => Some(c),
            _ => None,
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        let mut rest = name;
        let mut mods = 0;
        if let Some(code) = name.strip_prefix("0x") {
            return char::from_u32(u32::from_str_radix(code, 16).ok()?).map(Self::char);
        }
        if let Some(letter) = name.strip_prefix('^').filter(|letter| !letter.is_empty()) {
            (rest, mods) = (letter, CTRL);
        }
        while let [letter, b'-', _, ..] = rest.as_bytes() {
            mods |= match letter {
                b'C' | b'c' => CTRL,
                b'M' | b'm' => META,
                b'S' | b's' => SHIFT,
                _ => return None,
            };
            rest = &rest[2..];
        }
        let mut one = rest.chars();
        let base = match (one.next(), one.next()) {
            (Some(c), None) => Base::Char(c),
            _ => match NAMES
                .iter()
                .find(|(known, _)| known.eq_ignore_ascii_case(rest))
            {
                Some(&(_, base)) => base,
                None => match rest.strip_prefix(['F', 'f']).and_then(|n| n.parse().ok()) {
                    Some(n @ 1..=12) => Base::F(n),
                    _ => match rest.strip_prefix("User").and_then(|n| n.parse().ok()) {
                        Some(n) => Base::User(n),
                        None => mouse(rest)?,
                    },
                },
            },
        };
        Some(Self { mods, base }.settled())
    }

    /// `None` is a name too, for no key.
    pub fn parse_or_none(name: &str) -> Option<Option<Self>> {
        if name.eq_ignore_ascii_case("none") {
            Some(None)
        } else {
            Self::parse(name).map(Some)
        }
    }

    /// Letters with Ctrl are small ones, and some of them are keys with a name.
    fn settled(self) -> Self {
        let Self { mut mods, mut base } = self;
        if let Base::Char(c) = base {
            if mods & CTRL != 0 {
                base = Base::Char(c.to_ascii_lowercase());
            }
            if mods & SHIFT != 0 && c == '\t' {
                (mods, base) = (mods & !SHIFT, Base::BTab);
            }
            if mods & CTRL != 0 && c == '[' {
                (mods, base) = (mods & !CTRL, Base::Char('\x1b'));
            }
        }
        Self { mods, base }
    }
}

impl Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (bit, name) in [(CTRL, "C-"), (META, "M-"), (SHIFT, "S-")] {
            if self.mods & bit != 0 {
                f.write_str(name)?;
            }
        }
        match self.base {
            Base::F(n) => write!(f, "F{n}"),
            Base::User(n) => write!(f, "User{n}"),
            Base::Mouse(act, button, spot) => {
                let name = ACTS
                    .iter()
                    .find(|(_, known)| *known == act)
                    .map_or("MouseMove", |(name, _)| name);
                let spot = SPOTS
                    .iter()
                    .find(|(_, known)| *known == spot)
                    .map_or("", |(name, _)| name);
                match act {
                    Act::WheelUp | Act::WheelDown | Act::Move => write!(f, "{name}{spot}"),
                    _ => write!(f, "{name}{button}{spot}"),
                }
            }
            base => match NAMES.iter().find(|(_, known)| *known == base) {
                Some((name, _)) => f.write_str(name),
                None => match base {
                    Base::Char(c) => write!(f, "{c}"),
                    _ => Ok(()),
                },
            },
        }
    }
}

/// A mouse event as the terminal told it. The place is counted from 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mouse {
    /// The button and the modifiers, as in SGR reports.
    pub event: u8,
    pub released: bool,
    pub x: usize,
    pub y: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Input {
    Key(Key),
    Mouse(Mouse),
    /// Pasted text begins or ends.
    Paste(bool),
    Focus(bool),
    /// An answer of the terminal: the last byte of a sequence, and what it has before that.
    Answer(u8, Vec<u8>),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    Got(Input),
    /// More is to come, or, after a time, what is here is all.
    Wait,
    Empty,
}

/// Names for sequences that the terminal's own entry has for its keys.
#[derive(Default)]
pub struct Decoder {
    pub waiting: Vec<u8>,
    pub known: Vec<(Vec<u8>, Key)>,
}

impl Decoder {
    /// Take the next key. `expired` says that nothing came for a while, so an escape is a key itself.
    pub fn next(&mut self, expired: bool) -> Step {
        let Some(&first) = self.waiting.first() else {
            return Step::Empty;
        };
        let known = self
            .known
            .iter()
            .filter(|(bytes, _)| self.waiting.starts_with(bytes))
            .max_by_key(|(bytes, _)| bytes.len());
        if let Some((bytes, key)) = known {
            return self.took(bytes.len(), Input::Key(*key));
        }
        if first != 0x1b {
            return self.plain(0, 0, expired);
        }
        match (self.waiting.get(1), self.waiting.get(2)) {
            (None, _) if !expired => Step::Wait,
            (None, _) => self.took(1, Input::Key(Key::char('\x1b'))),
            (Some(b'[' | b'O'), None) if !expired => Step::Wait,
            (Some(b'['), Some(_)) => self.control(1, 0, expired),
            (Some(b'O'), Some(_)) => self.single(1, 0),
            (Some(b']' | b'P'), Some(_)) => self.string(expired),
            (Some(0x1b), Some(b'[')) if self.waiting.len() > 3 || !expired => {
                self.control(2, META, expired)
            }
            (Some(0x1b), Some(b'O')) if self.waiting.len() > 3 => self.single(2, META),
            (Some(0x1b), None) if !expired => Step::Wait,
            (Some(0x1b), _) => self.took(
                2,
                Input::Key(Key {
                    mods: META,
                    base: Base::Char('\x1b'),
                }),
            ),
            _ => self.plain(1, META, expired),
        }
    }

    fn took(&mut self, count: usize, input: Input) -> Step {
        self.waiting.drain(..count);
        Step::Got(input)
    }

    /// A character, maybe with Ctrl.
    fn plain(&mut self, at: usize, mods: u8, expired: bool) -> Step {
        let first = self.waiting[at];
        let (count, key) = match first {
            0 => (
                1,
                Key {
                    mods: mods | CTRL,
                    base: Base::Char(' '),
                },
            ),
            b'\t' | b'\r' | 0x1b => (
                1,
                Key {
                    mods,
                    base: Base::Char(char::from(first)),
                },
            ),
            0x7f => (
                1,
                Key {
                    mods,
                    base: Base::BSpace,
                },
            ),
            1..=31 => (
                1,
                Key {
                    mods: mods | CTRL,
                    base: Base::Char(char::from(first + if first < 27 { 0x60 } else { 0x40 })),
                },
            ),
            b' '..=b'~' => (
                1,
                Key {
                    mods,
                    base: Base::Char(char::from(first)),
                },
            ),
            _ => {
                let length = match first {
                    0xc2..=0xdf => 2,
                    0xe0..=0xef => 3,
                    0xf0..=0xf4 => 4,
                    _ => 1,
                };
                let there = &self.waiting[at..self.waiting.len().min(at + length)];
                match std::str::from_utf8(there) {
                    Ok(text) => (
                        length,
                        Key {
                            mods,
                            base: Base::Char(text.chars().next().unwrap_or(' ')),
                        },
                    ),
                    Err(error) if error.error_len().is_none() && !expired => return Step::Wait,
                    Err(_) => {
                        let text = crate::text::from_bytes(&there[..1]);
                        (
                            1,
                            Key {
                                mods,
                                base: Base::Char(text.chars().next().unwrap_or(' ')),
                            },
                        )
                    }
                }
            }
        };
        self.took(at + count, Input::Key(key))
    }

    /// ESC O and a letter.
    fn single(&mut self, at: usize, mods: u8) -> Step {
        let last = self.waiting[at + 1];
        let base = match last {
            b'j'..=b'y' => Base::Pad(char::from(last - 0x40)),
            b'M' => Base::Pad('\r'),
            _ => match letter(last) {
                Some(base) => base,
                None => return self.plain(1, mods | META, true),
            },
        };
        self.took(at + 2, Input::Key(Key { mods, base }))
    }

    /// ESC [ and a sequence.
    fn control(&mut self, at: usize, mods: u8, expired: bool) -> Step {
        let body = &self.waiting[at + 1..];
        if body.first() == Some(&b'M') {
            let &[_, event, x, y, ..] = body else {
                return if expired { self.drop_all() } else { Step::Wait };
            };
            let place = |byte: u8| usize::from(byte.saturating_sub(33));
            let event = event.wrapping_sub(32);
            let mouse = Mouse {
                event,
                released: event & 3 == 3 && event & 0x60 == 0,
                x: place(x),
                y: place(y),
            };
            return self.took(at + 5, Input::Mouse(mouse));
        }
        let Some(end) = body.iter().position(|byte| !matches!(byte, b' '..=b'?')) else {
            return if expired || body.len() > 256 {
                self.drop_all()
            } else {
                Step::Wait
            };
        };
        let (last, inside) = (body[end], body[..end].to_vec());
        let count = at + end + 2;
        let numbers: Vec<u32> = inside
            .split(|&b| b == b';')
            .map(|part| {
                let digits = part
                    .iter()
                    .skip_while(|b| !b.is_ascii_digit())
                    .take_while(|b| b.is_ascii_digit());
                digits.fold(0u32, |n, &digit| {
                    n.saturating_mul(10).saturating_add(u32::from(digit - b'0'))
                })
            })
            .collect();
        let number = |at: usize| numbers.get(at).copied().unwrap_or(0);
        if inside.first() == Some(&b'<') && matches!(last, b'M' | b'm') {
            let place = |at: usize| number(at).saturating_sub(1).min(9999) as usize;
            let mouse = Mouse {
                event: number(0) as u8,
                released: last == b'm',
                x: place(1),
                y: place(2),
            };
            return self.took(count, Input::Mouse(mouse));
        }
        if matches!(inside.first(), Some(b'?' | b'>' | b'<' | b'=')) && !matches!(last, b'h' | b'l')
            || matches!(last, b'R' | b't' | b'n' | b'c' | b'y')
                && !(last == b'R' && inside.is_empty())
        {
            return self.took(count, Input::Answer(last, inside));
        }
        let with = |n: u32| {
            let bits = n.saturating_sub(1);
            mods | if bits & 1 != 0 { SHIFT } else { 0 }
                | if bits & 2 != 0 { META } else { 0 }
                | if bits & 4 != 0 { CTRL } else { 0 }
        };
        let key = match last {
            b'I' if inside.is_empty() => return self.took(count, Input::Focus(true)),
            b'O' if inside.is_empty() => return self.took(count, Input::Focus(false)),
            b'~' => match (number(0), tilde(number(0))) {
                (200, _) => return self.took(count, Input::Paste(true)),
                (201, _) => return self.took(count, Input::Paste(false)),
                (27, _) => extended(number(2), with(number(1))),
                (_, base) => base.map(|base| Key {
                    mods: with(number(1)),
                    base,
                }),
            },
            b'^' | b'$' | b'@' => tilde(number(0)).map(|base| Key {
                mods: mods
                    | match last {
                        b'^' => CTRL,
                        b'$' => SHIFT,
                        _ => CTRL | SHIFT,
                    },
                base,
            }),
            b'u' => extended(number(0), with(number(1))),
            b'a'..=b'd' => letter(last.to_ascii_uppercase()).map(|base| Key {
                mods: mods | SHIFT,
                base,
            }),
            b'Z' => Some(Key {
                mods,
                base: Base::BTab,
            }),
            _ => letter(last)
                .filter(|_| number(0) <= 1 && number(1) <= 16)
                .map(|base| Key {
                    mods: with(number(1)),
                    base,
                }),
        };
        match key {
            Some(key) => self.took(count, Input::Key(key)),
            // What nobody knows goes on as it is.
            None => self.plain(1, META, true),
        }
    }

    /// An answer that is a string: OSC or DCS.
    fn string(&mut self, expired: bool) -> Step {
        let body = &self.waiting[2..];
        let end = body.iter().enumerate().find_map(|(at, &byte)| match byte {
            7 => Some((at, 1)),
            0x1b if body.get(at + 1) == Some(&b'\\') => Some((at, 2)),
            _ => None,
        });
        match end {
            Some((end, mark)) => {
                let (kind, inside) = (self.waiting[1], body[..end].to_vec());
                self.took(end + 2 + mark, Input::Answer(kind, inside))
            }
            None if !expired && body.len() < 1 << 20 => Step::Wait,
            // It is Alt with a bracket or a P.
            None => self.plain(1, META, true),
        }
    }

    fn drop_all(&mut self) -> Step {
        self.waiting.clear();
        Step::Empty
    }
}

/// A key that the terminal told by the number of its character.
fn extended(code: u32, mods: u8) -> Option<Key> {
    let c = char::from_u32(code)?;
    let base = if c == '\x7f' {
        Base::BSpace
    } else {
        Base::Char(c)
    };
    // A character has Shift in it already.
    let mods = if matches!(base, Base::Char(c) if !c.is_control() && c != ' ') {
        mods & !SHIFT
    } else {
        mods
    };
    Some(Key { mods, base }.settled())
}

fn letter(last: u8) -> Option<Base> {
    Some(match last {
        b'A' => Base::Up,
        b'B' => Base::Down,
        b'C' => Base::Right,
        b'D' => Base::Left,
        b'F' => Base::End,
        b'H' => Base::Home,
        b'P'..=b'S' => Base::F(last - b'P' + 1),
        _ => return None,
    })
}

fn tilde(number: u32) -> Option<Base> {
    Some(match number {
        1 | 7 => Base::Home,
        2 => Base::Insert,
        3 => Base::Delete,
        4 | 8 => Base::End,
        5 => Base::PPage,
        6 => Base::NPage,
        11..=15 => Base::F(number as u8 - 10),
        17..=21 => Base::F(number as u8 - 11),
        23 | 24 => Base::F(number as u8 - 12),
        _ => return None,
    })
}

/// What a key gives a program, by the modes that it set in its terminal.
pub struct Modes {
    pub cursor: bool,
    pub pad: bool,
    /// How much the program wants to hear of modifiers, 0 to 2.
    pub extended: u8,
    pub csi_u: bool,
    pub backspace: u8,
}

impl Modes {
    pub fn of(vt: &TermEmu, extended: bool, csi_u: bool, backspace: Option<Key>) -> Self {
        let backspace = match backspace {
            Some(Key {
                mods: CTRL,
                base: Base::Char('?'),
            })
            | None => 0x7f,
            Some(Key {
                mods: CTRL,
                base: Base::Char(c),
            }) => c as u8 & 31,
            Some(Key {
                base: Base::Char(c),
                ..
            }) if c.is_ascii() => c as u8,
            _ => 0x7f,
        };
        Self {
            cursor: vt.application_cursor_keys(),
            pad: vt.keypad_mode(),
            extended: if extended { vt.key_mode() } else { 0 },
            csi_u,
            backspace,
        }
    }
}

/// The control character that a terminal has for Ctrl and this one.
fn control(c: char) -> Option<u8> {
    Some(match c {
        ' ' | '@' | '2' => 0,
        'a'..='z' => c as u8 & 31,
        '[' | '3' => 27,
        '\\' | '4' => 28,
        ']' | '5' => 29,
        '^' | '6' => 30,
        '_' | '/' | '-' | '7' => 31,
        '?' | '8' => 127,
        _ => return None,
    })
}

pub fn encode(key: Key, modes: &Modes, out: &mut Vec<u8>) {
    let Key { mods, base } = key;
    // The number that sequences have for modifiers.
    let number = 1
        + if mods & SHIFT != 0 { 1 } else { 0 }
        + if mods & META != 0 { 2 } else { 0 }
        + if mods & CTRL != 0 { 4 } else { 0 };
    if let Base::Char(c) = base {
        let strange = mods & CTRL != 0 && control(c).is_none() || mods & SHIFT != 0;
        let both = mods & (CTRL | META) == CTRL | META;
        if modes.extended == 2 && mods != 0 && mods != SHIFT
            || modes.extended == 1 && (strange || both)
        {
            let code = u32::from(c);
            let text = if modes.csi_u {
                format!("\x1b[{code};{number}u")
            } else {
                format!("\x1b[27;{number};{code}~")
            };
            return out.extend_from_slice(text.as_bytes());
        }
        if mods & META != 0 {
            out.push(0x1b);
        }
        match control(c).filter(|_| mods & CTRL != 0) {
            Some(byte) => out.push(byte),
            None => out.extend_from_slice(&crate::text::to_bytes(c.encode_utf8(&mut [0; 4]))),
        }
        return;
    }
    let with = |first: &str, last: char| {
        if number == 1 {
            format!("\x1b[{first}{last}")
        } else {
            format!("\x1b[{first};{number}{last}")
        }
    };
    let arrow = |last: char| match (number, modes.cursor) {
        (1, true) => format!("\x1bO{last}"),
        (1, false) => format!("\x1b[{last}"),
        _ => format!("\x1b[1;{number}{last}"),
    };
    let edge = |plain: &str, last: char| {
        if number == 1 {
            format!("\x1b[{plain}~")
        } else {
            format!("\x1b[1;{number}{last}")
        }
    };
    let sequence = match base {
        Base::BSpace => {
            if mods & META != 0 {
                out.push(0x1b);
            }
            out.push(if mods & CTRL != 0 {
                modes.backspace ^ (8 ^ 0x7f)
            } else {
                modes.backspace
            });
            return;
        }
        Base::Up => arrow('A'),
        Base::Down => arrow('B'),
        Base::Right => arrow('C'),
        Base::Left => arrow('D'),
        Base::Home => edge("1", 'H'),
        Base::End => edge("4", 'F'),
        Base::Insert => with("2", '~'),
        Base::Delete => with("3", '~'),
        Base::PPage => with("5", '~'),
        Base::NPage => with("6", '~'),
        Base::BTab => "\x1b[Z".to_owned(),
        Base::F(n @ 1..=4) => {
            let last = char::from(b'O' + n);
            if number == 1 {
                format!("\x1bO{last}")
            } else {
                format!("\x1b[1;{number}{last}")
            }
        }
        Base::F(n) => with(
            &(n + match n {
                5 => 10,
                6..=10 => 11,
                _ => 12,
            })
            .to_string(),
            '~',
        ),
        Base::Pad(c) if modes.pad => format!(
            "\x1bO{}",
            if c == '\r' {
                'M'
            } else {
                char::from(c as u8 + 0x40)
            }
        ),
        Base::Pad(c) => c.to_string(),
        Base::Char(_) | Base::Any | Base::Mouse(..) | Base::User(_) => return,
    };
    if mods & META != 0 && matches!(base, Base::Pad(_) | Base::BTab) {
        out.push(0x1b);
    }
    out.extend_from_slice(sequence.as_bytes());
}
