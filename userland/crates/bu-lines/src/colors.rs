//! Highlight groups, color schemes, and what `:match` marks. Vim's reference manual, syntax.txt.
//! The colors in schemes.tsv are those that `:highlight` shows in the reference.
use super::{pattern::Pattern, value::Value, Editor, Result, WRITE};
use bu_mux::cell::{self, Colour};
use std::{collections::BTreeMap, io, io::Write, rc::Rc};

const SCHEMES: &str = include_str!("colors/schemes.tsv");
/// The names of X11's colors that the reference knows, without the shades of gray.
const NAMES: &str = include_str!("colors/names.txt");

pub(crate) const NO_GROUP: &str = "E411: Highlight group not found";
pub(crate) const NO_NAME: &str = "E28: No such highlight group name";
pub(crate) const NO_COLOR: &str = "E421: Color name or number not recognized";
pub(crate) const NO_ARGUMENT: &str = "E423: Illegal argument";
pub(crate) const NO_SIGN: &str = "E416: Missing equal sign";
pub(crate) const NO_VALUE: &str = "E418: Illegal value";
pub(crate) const NO_LOOK: &str = "E254: Cannot allocate color";
pub(crate) const NO_SCHEME: &str = "E185: Cannot find color scheme";
pub(crate) const NO_PART: &str = "E410: Invalid :syntax subcommand";
pub(crate) const FEW: &str = "E412: Not enough arguments";
pub(crate) const MANY: &str = "E413: Too many arguments";
pub(crate) const BAD: &str = "E475: Invalid argument";
pub(crate) const NO_ID: &str = "E803: ID not found";
const HAS_SETTINGS: &str = "E414: Group has settings, highlight link ignored";
const NO_NUMBER: &str = "E419: FG color unknown";
const NO_ITEMS: &[u8] = b"No Syntax items defined for this buffer\n";

/// Attributes of a character, in the order in which they are named.
const ATTRIBUTES: [&str; 11] = [
    "bold",
    "standout",
    "underline",
    "undercurl",
    "underdouble",
    "underdotted",
    "underdashed",
    "italic",
    "reverse",
    "nocombine",
    "strikethrough",
];
const BOLD: u16 = 1;
const ITALIC: u16 = 1 << 7;
const UNDERLINE: u16 = 1 << 2;

/// How a character looks: its attributes, and its colors. No color is 0, one of the terminal's
/// own is its number and 1, and one of RGB has another bit above.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Look {
    on: u16,
    fg: u32,
    bg: u32,
}
const RGB: u32 = 1 << 24;
/// The attributes that programs in a terminal have too.
const SHARED: [(u16, u16); 9] = [
    (cell::BOLD, BOLD),
    (cell::UNDERSCORE, UNDERLINE),
    (cell::CURLY, 1 << 3),
    (cell::DOUBLE, 1 << 4),
    (cell::DOTTED, 1 << 5),
    (cell::DASHED, 1 << 6),
    (cell::ITALICS, ITALIC),
    (cell::REVERSE, 1 << 8),
    (cell::STRIKE, 1 << 10),
];

mod asked;
mod rules;

impl Look {
    pub const NONE: Self = Self {
        on: 0,
        fg: 0,
        bg: 0,
    };

    /// This look with another one on top of it.
    pub fn under(self, top: Self) -> Self {
        let pick = |top, own| if top == 0 { own } else { top };
        Self {
            on: self.on | top.on,
            fg: pick(top.fg, self.fg),
            bg: pick(top.bg, self.bg),
        }
    }
    /// Whether a blank looks as if it had nothing.
    pub fn is_blank(self) -> bool {
        self.bg == 0 && self.on & !(BOLD | ITALIC) == 0
    }

    /// Turn from any other look to this one: ECMA-48, SGR, with the usual colors.
    pub fn turn(self, out: &mut Vec<u8>) {
        out.extend(b"\x1b[");
        let start = out.len();
        let mut put = |code: std::fmt::Arguments| {
            if out.len() > start {
                out.push(b';');
            }
            let _ = out.write_fmt(code);
        };
        // A plain underline stands for the others.
        let signs = [
            (BOLD, 1),
            (ITALIC, 3),
            (0b111_1100, 4),
            (1 << 1 | 1 << 8, 7),
        ];
        for (bits, sign) in signs.into_iter().chain([(1 << 10, 9)]) {
            if self.on & bits != 0 {
                put(format_args!("{sign}"));
            }
        }
        for (color, base) in [(self.fg, 30), (self.bg, 40)] {
            match color {
                0 => {}
                1..=8 => put(format_args!("{}", base + color - 1)),
                9..=16 => put(format_args!("{}", base + 60 + color - 9)),
                _ if color & RGB != 0 => {
                    let [_, r, g, b] = color.to_be_bytes();
                    put(format_args!("{};2;{r};{g};{b}", base + 8));
                }
                _ => put(format_args!("{};5;{}", base + 8, color - 1)),
            }
        }
        out.push(b'm');
    }
}

/// The groups that the screen uses for its own parts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Normal,
    NonText,
    EndOfBuffer,
    SpecialKey,
    LineNr,
    LineNrAbove,
    LineNrBelow,
    CursorLineNr,
    StatusLine,
    StatusLineNC,
    VertSplit,
    TabLine,
    TabLineSel,
    TabLineFill,
    Search,
    CurSearch,
    IncSearch,
    Visual,
    ErrorMsg,
    WarningMsg,
    ModeMsg,
    MoreMsg,
    Question,
    Title,
    Directory,
    Pmenu,
    PmenuSel,
    PmenuSbar,
    PmenuThumb,
    WildMenu,
    ToolbarLine,
    ToolbarButton,
    MatchParen,
    ColorColumn,
    CursorLine,
    CursorColumn,
    SignColumn,
    Folded,
    FoldColumn,
    CursorLineFold,
    CursorLineSign,
    QuickFixLine,
    Conceal,
    DiffAdd,
    DiffChange,
    DiffDelete,
    DiffText,
    SpellBad,
    SpellCap,
    SpellRare,
    SpellLocal,
}
const PARTS: [&str; 51] = [
    "Normal",
    "NonText",
    "EndOfBuffer",
    "SpecialKey",
    "LineNr",
    "LineNrAbove",
    "LineNrBelow",
    "CursorLineNr",
    "StatusLine",
    "StatusLineNC",
    "VertSplit",
    "TabLine",
    "TabLineSel",
    "TabLineFill",
    "Search",
    "CurSearch",
    "IncSearch",
    "Visual",
    "ErrorMsg",
    "WarningMsg",
    "ModeMsg",
    "MoreMsg",
    "Question",
    "Title",
    "Directory",
    "Pmenu",
    "PmenuSel",
    "PmenuSbar",
    "PmenuThumb",
    "WildMenu",
    "ToolbarLine",
    "ToolbarButton",
    "MatchParen",
    "ColorColumn",
    "CursorLine",
    "CursorColumn",
    "SignColumn",
    "Folded",
    "FoldColumn",
    "CursorLineFold",
    "CursorLineSign",
    "QuickFixLine",
    "Conceal",
    "DiffAdd",
    "DiffChange",
    "DiffDelete",
    "DiffText",
    "SpellBad",
    "SpellCap",
    "SpellRare",
    "SpellLocal",
];

/// The kinds of words in code, each with the letter that stands for it in the tables of
/// syntax.rs.
const KINDS: &[(u8, &str)] = &[
    (b'C', "Comment"),
    (b'K', "Constant"),
    (b'S', "String"),
    (b'H', "Character"),
    (b'N', "Number"),
    (b'B', "Boolean"),
    (b'F', "Float"),
    (b'I', "Identifier"),
    (b'U', "Function"),
    (b'T', "Statement"),
    (b'c', "Conditional"),
    (b'r', "Repeat"),
    (b'l', "Label"),
    (b'o', "Operator"),
    (b'k', "Keyword"),
    (b'x', "Exception"),
    (b'P', "PreProc"),
    (b'i', "Include"),
    (b'D', "Define"),
    (b'M', "Macro"),
    (b'p', "PreCondit"),
    (b'Y', "Type"),
    (b's', "StorageClass"),
    (b't', "Structure"),
    (b'd', "Typedef"),
    (b'X', "Special"),
    (b'h', "SpecialChar"),
    (b'g', "Tag"),
    (b'e', "Delimiter"),
    (b'm', "SpecialComment"),
    (b'b', "Debug"),
    (b'_', "Underlined"),
    (b'E', "Error"),
    (b'!', "Todo"),
    (b'W', "Title"),
    (b'+', "Added"),
    (b'~', "Changed"),
    (b'-', "Removed"),
    (b'/', "Directory"),
    (b'#', "LineNr"),
];
/// The groups of one language that a color scheme names, and those that have attributes only.
/// Each has what it is linked to, or its attributes.
const FINE: &[(u8, &str, &str, u16)] = &[
    (128, "javaScriptFunction", "Keyword", 0),
    (129, "javaScriptIdentifier", "Identifier", 0),
    (130, "sqlKeyword", "Special", 0),
    (131, "yamlBlockMappingKey", "Identifier", 0),
    (132, "rubyMacro", "Macro", 0),
    (133, "rubyDefine", "Define", 0),
    (135, "vimOper", "Operator", 0),
    (136, "vimSep", "Delimiter", 0),
    (137, "vimParenSep", "Delimiter", 0),
    (138, "vimCommentString", "String", 0),
    (139, "markdownUrl", "Float", 0),
    (140, "htmlBold", "", BOLD),
    (141, "htmlItalic", "", ITALIC),
    (142, "htmlBoldItalic", "", BOLD | ITALIC),
    (143, "htmlUnderline", "", UNDERLINE),
    (144, "htmlBoldUnderline", "", BOLD | UNDERLINE),
    (145, "htmlUnderlineItalic", "", ITALIC | UNDERLINE),
    (146, "htmlStrike", "", 1 << 10),
];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Color {
    #[default]
    None,
    Fore,
    Back,
    Number(u8),
}

#[derive(Clone, Debug, Default)]
struct Group {
    name: String,
    /// The attributes for a terminal without colors, one with some, and one with all.
    on: [u16; 3],
    fg: Color,
    bg: Color,
    /// The names of the colors of RGB: of the text, behind it, and under it.
    rgb: [String; 3],
    link: Option<usize>,
    /// The user gave it a look.
    own: bool,
}

impl Group {
    fn is_empty(&self) -> bool {
        self.on == [0; 3]
            && (self.fg, self.bg) == (Color::None, Color::None)
            && self.rgb.iter().all(String::is_empty)
    }
    fn clear(&mut self) {
        *self = Self {
            name: std::mem::take(&mut self.name),
            ..Self::default()
        };
    }
}

/// What `:match` or matchadd() marks.
#[derive(Clone)]
pub struct Match {
    pub id: i64,
    pub group: Vec<u8>,
    pub priority: i64,
    pub pattern: Vec<u8>,
    /// What it marks: what a pattern matches, or places, each a line, or a line with a column
    /// from 1 and a number of bytes.
    pub re: Option<Rc<Pattern>>,
    pub places: Vec<Vec<usize>>,
    /// The character that is shown for the text, if its group is Conceal.
    pub conceal: Option<char>,
}

#[derive(Default)]
pub struct Colors {
    groups: Vec<Group>,
    names: BTreeMap<String, usize>,
    /// Whether code is colored.
    pub on: bool,
    /// Only texts whose option syntax somebody sets are colored.
    pub(crate) manual: bool,
    /// The files for a language are read now.
    loading: bool,
    /// Whether the bracket that belongs to the one at the cursor stands out.
    pub brackets: bool,
    /// What a new screen has to be asked for again.
    stale: bool,
    looks: Vec<Look>,
    parts: Vec<Look>,
    /// How each of the groups looks, and the kind of words in code that it is.
    own: Vec<(Look, u8)>,
    /// How many colors of its own the terminal has.
    count: i64,
    /// The option termguicolors: all of RGB.
    all: bool,
    /// Whether a scheme or an option of the user chose the background.
    chosen: bool,
    /// A scheme is being read, or the background changes for another reason than :set.
    reading: bool,
    still: bool,
    /// The background of the terminal is dark.
    terminal: bool,
    /// The whole screen was drawn again, so the command that did it is not on it.
    pub repaint: bool,
    last_id: i64,
}

fn attributes(text: &str) -> Option<u16> {
    let mut on = 0;
    for word in text.split(',').filter(|word| !word.is_empty()) {
        let word = word.to_ascii_lowercase();
        on |= match &word[..] {
            "none" | "-" => 0,
            "inverse" => 1 << 8,
            _ => 1 << ATTRIBUTES.iter().position(|name| *name == word)?,
        };
    }
    Some(on)
}
fn named(on: u16) -> String {
    let names = ATTRIBUTES.iter().enumerate();
    let names = names.filter(|(i, _)| on & 1 << i != 0);
    names.map(|(_, name)| *name).collect::<Vec<_>>().join(",")
}

/// A color of RGB by its name or as #rrggbb.
pub(crate) fn rgb(name: &str) -> Option<u32> {
    let hex = |digits: &str| u32::from_str_radix(digits, 16).ok();
    if let Some(digits) = name.strip_prefix('#') {
        return hex(digits).filter(|_| digits.len() == 6);
    }
    let name: String = name.chars().filter(|&c| c != ' ').collect();
    let name = name.to_ascii_lowercase();
    if let Some(shade) = name.strip_prefix("gray").or(name.strip_prefix("grey")) {
        let shade = shade.parse::<u32>().ok().filter(|shade| *shade <= 100);
        if let Some(shade) = shade {
            return Some((f64::from(shade) * 2.55 + 0.5) as u32 * 0x01_01_01);
        }
    }
    let mut words = NAMES.split_ascii_whitespace();
    while let Some(word) = words.next() {
        let color = words.next()?;
        if word == name {
            return hex(color);
        }
    }
    None
}

/// The names of the terminal's own colors: the number with 256 colors, and with 8, where the
/// second half of them is bold.
const NUMBERS: &[(&str, u8, u8)] = &[
    ("black", 0, 0),
    ("darkblue", 4, 4),
    ("darkgreen", 2, 2),
    ("darkcyan", 6, 6),
    ("darkred", 1, 1),
    ("darkmagenta", 5, 5),
    ("brown", 130, 3),
    ("darkyellow", 3, 3),
    ("lightgray", 7, 7),
    ("lightgrey", 7, 7),
    ("gray", 248, 7),
    ("grey", 248, 7),
    ("darkgray", 242, 8),
    ("darkgrey", 242, 8),
    ("blue", 12, 12),
    ("lightblue", 81, 12),
    ("green", 10, 10),
    ("lightgreen", 121, 10),
    ("cyan", 14, 14),
    ("lightcyan", 159, 14),
    ("red", 9, 9),
    ("lightred", 224, 9),
    ("magenta", 13, 13),
    ("lightmagenta", 225, 13),
    ("yellow", 11, 11),
    ("lightyellow", 229, 11),
    ("white", 15, 15),
];

/// The columns that the option colorcolumn names, from 0. Some count from the option textwidth,
/// and are none without it.
pub fn columns(value: &[u8], textwidth: usize) -> Option<Vec<usize>> {
    let mut found = Vec::new();
    for part in value.split(|&b| b == b',').filter(|part| !part.is_empty()) {
        let part = std::str::from_utf8(part).ok()?;
        let number: isize = part.parse().ok()?;
        let column = match part.starts_with(['+', '-']) {
            true if textwidth == 0 => continue,
            true => isize::try_from(textwidth)
                .ok()
                .and_then(|width| width.checked_add(number)),
            false if number == 0 => continue,
            false => Some(number),
        };
        // One that is not on any screen is none.
        let column = column.and_then(|column| column.checked_sub(1));
        found.extend(column.and_then(|column| usize::try_from(column).ok()));
    }
    Some(found)
}

fn lower(name: &[u8]) -> String {
    String::from_utf8_lossy(name).to_ascii_lowercase()
}
/// The first word, and what comes after it and the blanks.
fn word(text: &[u8]) -> (&[u8], &[u8]) {
    let text = text.trim_ascii_start();
    let end = text.iter().position(u8::is_ascii_whitespace);
    let (word, rest) = text.split_at(end.unwrap_or(text.len()));
    (word, rest.trim_ascii_start())
}

impl Colors {
    pub(crate) fn group(&mut self, name: &str) -> usize {
        let key = name.to_ascii_lowercase();
        if let Some(&at) = self.names.get(&key) {
            return at;
        }
        self.groups.push(Group {
            name: name.to_owned(),
            ..Group::default()
        });
        self.names.insert(key, self.groups.len() - 1);
        self.groups.len() - 1
    }
    pub fn knows(&self, name: &[u8]) -> bool {
        self.find(name).is_some()
    }
    fn find(&self, name: &[u8]) -> Option<usize> {
        self.names.get(&lower(name)).copied()
    }

    /// Give the groups what a part of the table has for them.
    fn apply(&mut self, section: &str, keep: bool) {
        let mut parts = SCHEMES.split("# ").skip(1);
        let Some(part) = parts.find(|part| part.lines().next() == Some(section)) else {
            return;
        };
        for line in part.lines().skip(1) {
            let mut fields = line.split('\t');
            let at = self.group(fields.next().unwrap_or_default());
            if keep && self.groups[at].own {
                continue;
            }
            self.groups[at].clear();
            for (kind, field) in fields.enumerate() {
                if let Some(link) = field.strip_prefix('>') {
                    self.groups[at].link = Some(self.group(link));
                    continue;
                }
                let words: Vec<&str> = field.split(' ').collect();
                let group = &mut self.groups[at];
                let number = |word: &str| word.parse().map_or(Color::None, Color::Number);
                match (kind, &words[..]) {
                    (0, [on]) => group.on[0] = attributes(on).unwrap_or(0),
                    (1 | 2, [on, fg, bg]) if (kind == 1) == (self.count > 16) => {
                        group.on[1] = attributes(on).unwrap_or(0);
                        (group.fg, group.bg) = (number(fg), number(bg));
                    }
                    (3, [on, names @ ..]) => {
                        group.on[2] = attributes(on).unwrap_or(0);
                        for (own, name) in group.rgb.iter_mut().zip(names) {
                            *own = name.trim_matches('-').to_owned();
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    /// The groups as they are at first, and with `keep` those of the user as they are.
    fn reset(&mut self, dark: bool, keep: bool) {
        self.stale = true;
        for group in &mut self.groups {
            if !(keep && group.own) {
                group.clear();
            }
        }
        self.apply("light", keep);
        if dark {
            self.apply("dark", keep);
        }
        for (_, name, link, on) in FINE {
            let at = self.group(name);
            if keep && self.groups[at].own {
                continue;
            }
            self.groups[at].on = [*on; 3];
            self.groups[at].link = match link.is_empty() {
                true => None,
                false => Some(self.group(link)),
            };
        }
    }

    fn look_of(&self, mut at: usize) -> Look {
        for _ in 0..100 {
            match self.groups[at].link {
                Some(link) => at = link,
                None => break,
            }
        }
        let group = &self.groups[at];
        let normal = self.names.get("normal").map(|&at| &self.groups[at]);
        if self.all {
            let color = |name: &str, i: usize| match &name.to_ascii_lowercase()[..] {
                "fg" | "foreground" => normal.and_then(|normal| rgb(&normal.rgb[0])),
                "bg" | "background" => normal.and_then(|normal| rgb(&normal.rgb[1])),
                "" => None,
                _ => rgb(&group.rgb[i]),
            };
            let paint = |i: usize| color(&group.rgb[i], i).map_or(0, |color| color | RGB);
            // Measured: a terminal takes only the colors of gui.
            return Look {
                on: group.on[1],
                fg: paint(0),
                bg: paint(1),
            };
        }
        if self.count == 0 {
            return Look {
                on: group.on[0],
                ..Look::NONE
            };
        }
        let mut on = group.on[1];
        let mut paint = |color, fore: bool| {
            let color = match color {
                Color::Fore => normal.map_or(Color::None, |normal| normal.fg),
                Color::Back => normal.map_or(Color::None, |normal| normal.bg),
                color => color,
            };
            match color {
                Color::Number(n) if self.count <= 8 => {
                    if fore && n > 7 {
                        on |= BOLD;
                    }
                    u32::from(n % 8) + 1
                }
                Color::Number(n) => u32::from(n) + 1,
                _ => 0,
            }
        };
        let (fg, bg) = (paint(group.fg, true), paint(group.bg, false));
        Look { on, fg, bg }
    }

    /// How the kind of a word looks.
    pub fn kind(&self, kind: u8) -> Look {
        self.looks
            .get(usize::from(kind))
            .copied()
            .unwrap_or_default()
    }
    /// How a part of a line looks, with what the groups of the user's own are, which say as what
    /// kind of a word it counts.
    pub fn span(&self, span: &mut super::Span) -> Look {
        let own = (span.group as usize).checked_sub(1);
        match own.and_then(|at| self.own.get(at)) {
            Some((look, kind)) => {
                span.kind = *kind;
                *look
            }
            None if span.group > 0 => Look::NONE,
            None => self.kind(span.kind),
        }
    }
    /// The kind of words in code that a group is, by its name or that of what it leads to.
    fn letter(&self, mut at: usize) -> u8 {
        for _ in 0..100 {
            let name = &self.groups[at].name[..];
            if let Some(own) = KINDS.iter().find(|own| own.1.eq_ignore_ascii_case(name)) {
                return own.0;
            }
            match self.groups[at].link {
                Some(link) => at = link,
                None => break,
            }
        }
        0
    }
    pub fn part(&self, part: Part) -> Look {
        self.parts.get(part as usize).copied().unwrap_or_default()
    }
    /// Whether there is a group with a name.
    pub(crate) fn has(&self, name: &[u8]) -> bool {
        self.find(name).is_some()
    }
    /// The name of a group as it was written first.
    pub(crate) fn written(&self, name: &[u8]) -> Vec<u8> {
        let own = self.find(name).map(|at| self.groups[at].name.clone());
        own.map_or_else(|| name.to_vec(), String::into_bytes)
    }
    pub fn named(&self, group: &[u8]) -> Look {
        self.find(group).map_or(Look::NONE, |at| self.look_of(at))
    }

    /// The colors of a group as a program in a terminal has them: that of the text, and the one
    /// behind it.
    pub(crate) fn for_program(&self, group: &[u8]) -> [Colour; 2] {
        let look = self.named(group);
        [look.fg, look.bg].map(|color| match color {
            0 => Colour::Default,
            1..=16 => Colour::Basic(color as u8 - 1),
            _ if color & RGB != 0 => {
                let [_, r, g, b] = color.to_be_bytes();
                Colour::Rgb(r, g, b)
            }
            _ => Colour::Indexed((color - 1) as u8),
        })
    }
    /// How what a program in a terminal wrote looks here, with the first 16 colors that this has.
    pub(crate) fn of_program(&self, look: &cell::Look, palette: &[u32; 16]) -> Look {
        let paint = |color: Colour| {
            if self.all {
                return super::terminal::value_of(color, palette).map_or(0, |value| value | RGB);
            }
            match color.within(self.count.max(0) as u32) {
                _ if self.count <= 0 => 0,
                Colour::Basic(n) | Colour::Indexed(n) => u32::from(n) + 1,
                _ => 0,
            }
        };
        let bits = SHARED.iter().filter(|(own, _)| look.attrs & own != 0);
        Look {
            on: bits.map(|(_, bit)| bit).sum(),
            fg: paint(look.fg),
            bg: paint(look.bg),
        }
    }

    /// The look of User1 to User9 in a line that has another look than the one of the window
    /// with the cursor: it differs from that as the group does from the other.
    pub fn user(&self, number: u8, line: Look) -> Look {
        let own = self.named(format!("User{number}").as_bytes());
        let usual = self.part(Part::StatusLine);
        if own == Look::NONE || line == usual {
            return own;
        }
        let pick = |own, usual, line| if own == usual { line } else { own };
        Look {
            on: line.on ^ usual.on ^ own.on,
            fg: pick(own.fg, usual.fg, line.fg),
            bg: pick(own.bg, usual.bg, line.bg),
        }
    }

    /// What `:highlight` says about a group, in lines that are not wider than the screen.
    fn told(&self, at: usize, width: usize) -> String {
        let group = &self.groups[at];
        let mut text = format!("{:<14} xxx", group.name);
        let mut column = text.len();
        let number = |color| match color {
            Color::None => String::new(),
            Color::Fore => "fg".to_owned(),
            Color::Back => "bg".to_owned(),
            Color::Number(n) => n.to_string(),
        };
        let parts = [
            ("term", named(group.on[0])),
            ("cterm", named(group.on[1])),
            ("ctermfg", number(group.fg)),
            ("ctermbg", number(group.bg)),
            ("gui", named(group.on[2])),
            ("guifg", group.rgb[0].clone()),
            ("guibg", group.rgb[1].clone()),
            ("guisp", group.rgb[2].clone()),
        ];
        let parts = parts.into_iter().filter(|(_, value)| !value.is_empty());
        let mut words: Vec<_> = parts.map(|(key, value)| format!("{key}={value}")).collect();
        match group.link {
            Some(link) => words.push(format!("links to {}", self.groups[link].name)),
            None if words.is_empty() => words.push("cleared".to_owned()),
            None => {}
        }
        for word in words {
            let next = word.starts_with("links to ") && column > 18.max(group.name.len() + 4);
            if next || column + 1 + word.len() >= width {
                text += &format!("\n{:18}", "");
                column = 18;
            }
            text += &format!(" {word}");
            column += 1 + word.len();
        }
        text + "\n"
    }
}

impl Editor {
    /// Have the groups as they are at first, if nothing asked for them before.
    pub(crate) fn ensure_colors(&mut self) {
        let (count, all) = (self.colors(), self.flag("termguicolors"));
        if std::mem::replace(&mut self.colors.all, all) != all {
            self.colors.stale = true;
        }
        if self.colors.groups.is_empty() {
            self.colors.count = count;
            let dark = self.value("background") == b"dark";
            self.colors.reset(dark, false);
        } else if self.colors.count != count {
            // The numbers of the colors are others with 8 and with 256.
            self.colors.count = count;
            self.colors.stale = true;
            self.colors.reset(self.is_dark(), true);
        }
    }
    fn is_dark(&self) -> bool {
        self.value("background") == b"dark"
    }

    /// Look up the groups again, if something changed them since the last screen. Returns
    /// whether that is so.
    pub fn refresh_colors(&mut self) -> bool {
        self.ensure_colors();
        if !std::mem::take(&mut self.colors.stale) {
            return false;
        }
        let colors = &self.colors;
        let mut looks = vec![Look::NONE; 256];
        for (kind, name) in KINDS {
            looks[usize::from(*kind)] = colors.named(name.as_bytes());
        }
        for (kind, name, ..) in FINE {
            looks[usize::from(*kind)] = colors.named(name.as_bytes());
        }
        let own = 0..colors.groups.len();
        let own = own.map(|at| (colors.look_of(at), colors.letter(at)));
        self.colors.own = own.collect();
        let colors = &self.colors;
        let parts = PARTS.iter().map(|name| colors.named(name.as_bytes()));
        self.colors.parts = parts.collect();
        self.colors.looks = looks;
        true
    }

    /// The option background got a value, which gives the groups other colors.
    pub(crate) fn background_changed(&mut self) {
        if self.colors.still {
            return;
        }
        self.colors.chosen = true;
        self.colors.repaint = true;
        if self.colors.groups.is_empty() || self.colors.reading {
            return self.colors.reset(self.is_dark(), false);
        }
        let name = self.scheme();
        let own = name.as_ref().filter(|name| !is_known(name));
        let own = own.cloned();
        self.colors.reset(self.is_dark(), false);
        match name {
            // Those that come with the editor are for a dark background.
            Some(name) if own.is_none() && self.is_dark() && name != b"default" => {
                self.colors.apply(&lower(&name), false);
            }
            Some(_) if own.is_none() => drop(self.forget_variable(b"g:colors_name")),
            _ => {}
        }
        if let Some(name) = own {
            let _ = self.load_scheme(&name, &mut io::sink());
        }
    }
    /// The terminal said what its background is, which counts if nothing else says so.
    pub fn terminal_is_dark(&mut self, dark: bool) {
        self.colors.terminal = dark;
        self.guess_background(dark);
    }
    fn guess_background(&mut self, dark: bool) {
        if self.colors.chosen || dark == self.is_dark() {
            return;
        }
        self.set_background(dark);
        self.ensure_colors();
        self.colors.reset(dark, true);
    }

    fn set_background(&mut self, dark: bool) {
        let value = if dark { &b"dark"[..] } else { b"light" };
        self.colors.still = true;
        self.set_text("background", value.to_vec());
        self.colors.still = false;
    }

    fn scheme(&self) -> Option<Vec<u8>> {
        match self.variable(b"g:colors_name")? {
            Value::Text(name) => Some(name),
            _ => None,
        }
    }

    /// `:colorscheme`.
    pub(crate) fn colorscheme(&mut self, args: &[u8], out: &mut dyn Write) -> Result<()> {
        self.ensure_colors();
        let name = args.trim_ascii();
        if name.is_empty() {
            let name = self.scheme().unwrap_or_else(|| b"default".to_vec());
            return out
                .write_all(&[&name[..], b"\n"].concat())
                .map_err(|_| WRITE);
        }
        self.fire("ColorSchemePre", name, out)?;
        self.load_scheme(name, out)?;
        self.colors.repaint = true;
        self.fire("ColorScheme", name, out)
    }
    fn load_scheme(&mut self, name: &[u8], out: &mut dyn Write) -> Result<()> {
        if name.contains(&b'/') {
            return Err(self.blame(&[b"'", name, b"'"].concat(), NO_SCHEME));
        }
        let file = String::from_utf8_lossy(name).into_owned();
        let plain = !name.iter().any(|b| b"*?[".contains(b));
        let own = match plain {
            true => self.files_for(&format!("colors/{file}.vim"), true),
            false => Vec::new(),
        };
        if !own.is_empty() {
            self.colors.reading = true;
            let result = self.read_own(own, out);
            self.colors.reading = false;
            self.colors.stale = true;
            return result;
        }
        if !is_known(name) {
            return Err(self.blame(&[b"'", name, b"'"].concat(), NO_SCHEME));
        }
        let default = name == b"default";
        self.set_background(!default || self.colors.terminal);
        self.colors.chosen |= !default;
        self.colors.reset(self.is_dark(), false);
        if name != b"default" {
            self.colors.apply(&file, false);
        }
        let name = Value::Text(name.to_vec());
        self.set_variable(b"g:colors_name", name)
    }

    /// `:highlight`.
    pub(crate) fn highlight(&mut self, args: &[u8], bang: bool, out: &mut dyn Write) -> Result<()> {
        self.ensure_colors();
        let width = self.cols.unwrap_or(80);
        let whole = args.trim_ascii();
        let (mut first, mut rest) = word(whole);
        // Vim's reference manual, highlight-default: the rest of the word can be left out.
        let default = first.len() > 2 && b"default".starts_with(first);
        if default {
            (first, rest) = word(rest);
        }
        match first {
            b"" => {
                let all = 0..self.colors.groups.len();
                let text: String = all.map(|at| self.colors.told(at, width)).collect();
                self.table = true;
                return out.write_all(text.as_bytes()).map_err(|_| WRITE);
            }
            b"clear" if rest.is_empty() => {
                self.forget_variable(b"g:colors_name");
                self.colors.reset(self.is_dark(), false);
                self.colors.repaint = true;
                return Ok(());
            }
            b"clear" => {
                for name in rest.split(u8::is_ascii_whitespace) {
                    // Measured: a name that is not there yet is one after this.
                    let at = self.colors.group(&String::from_utf8_lossy(name));
                    self.colors.groups[at].clear();
                }
                self.colors.stale = true;
                return Ok(());
            }
            b"link" => return self.link(rest, whole, default, bang),
            _ => {}
        }
        if rest.is_empty() || rest.starts_with(b"\"") {
            let at = self.colors.find(first);
            let at = at.ok_or_else(|| self.blame(first, NO_GROUP))?;
            let text = self.colors.told(at, width);
            self.table = true;
            return out.write_all(text.as_bytes()).map_err(|_| WRITE);
        }
        let name = String::from_utf8_lossy(first).into_owned();
        let at = self.colors.group(&name);
        if default && !(self.colors.groups[at].is_empty() && self.colors.groups[at].link.is_none())
        {
            return Ok(());
        }
        self.colors.stale = true;
        let mut group = self.colors.groups[at].clone();
        group.link = None;
        group.own = true;
        let result = self.change_group(&mut group, rest);
        let back = (name.eq_ignore_ascii_case("normal"))
            .then_some(group.bg)
            .filter(|bg| *bg != self.colors.groups[at].bg);
        self.colors.groups[at] = group;
        result?;
        if let (Some(Color::Number(back)), false) = (back, self.colors.chosen) {
            // A dark color behind the text is a dark background.
            let dark = matches!(back, 0..=6 | 8);
            if !self.colors.all && self.colors.count > 0 && dark != self.is_dark() {
                self.guess_background(dark);
            }
        }
        Ok(())
    }

    fn change_group(&mut self, group: &mut Group, mut rest: &[u8]) -> Result<()> {
        while !rest.is_empty() && !rest.starts_with(b"\"") {
            let end = rest
                .iter()
                .position(|b| b.is_ascii_whitespace() || *b == b'=')
                .unwrap_or(rest.len());
            let (key, after) = rest.split_at(end);
            if key.eq_ignore_ascii_case(b"none") {
                group.clear();
                rest = after.trim_ascii_start();
                continue;
            }
            let after = after.trim_ascii_start();
            let Some(after) = after.strip_prefix(b"=") else {
                return Err(self.blame(key, NO_SIGN));
            };
            let after = after.trim_ascii_start();
            let value;
            if let Some(quoted) = after.strip_prefix(b"'") {
                let end = quoted.iter().position(|b| *b == b'\'');
                let end = end.ok_or("E475: Invalid argument")?;
                value = &quoted[..end];
                rest = quoted[end + 1..].trim_ascii_start();
            } else {
                (value, rest) = word(after);
            }
            let text = String::from_utf8_lossy(value).into_owned();
            if text.is_empty() {
                return Err("E417: Missing argument");
            }
            let none = text.eq_ignore_ascii_case("none");
            match &lower(key)[..] {
                key @ ("term" | "cterm" | "gui") => {
                    let on = attributes(&text).ok_or_else(|| self.blame(value, NO_VALUE))?;
                    group.on[match key {
                        "term" => 0,
                        "cterm" => 1,
                        _ => 2,
                    }] = on;
                }
                name @ ("ctermfg" | "ctermbg") => {
                    let fore = name == "ctermfg";
                    let color = self.color_named(&text).map_err(|error| {
                        let about = [key, b"=", value].concat();
                        self.blame(&about, error)
                    })?;
                    let color = match color {
                        Color::Number(n)
                            if self.colors.count <= 8
                                && n > 7
                                && !text.as_bytes()[0].is_ascii_digit() =>
                        {
                            if fore {
                                group.on[1] |= BOLD;
                            }
                            Color::Number(n - 8)
                        }
                        color => color,
                    };
                    match fore {
                        true => group.fg = color,
                        false => group.bg = color,
                    }
                }
                key @ ("guifg" | "guibg" | "guisp") => {
                    let at = match key {
                        "guifg" => 0,
                        "guibg" => 1,
                        _ => 2,
                    };
                    let known = ["fg", "bg", "foreground", "background"]
                        .contains(&&text.to_ascii_lowercase()[..]);
                    if !none && !known && rgb(&text).is_none() {
                        return Err(self.blame(value, NO_LOOK));
                    }
                    group.rgb[at] = if none { String::new() } else { text };
                }
                // Measured: a terminal with colors gets nothing of these.
                // The underline and the font of a terminal change nothing here.
                "font" | "start" | "stop" | "ctermul" | "ctermfont" => {}
                _ => {
                    let about = [key, b"=", value].concat();
                    return Err(self.blame(&about, NO_ARGUMENT));
                }
            }
        }
        Ok(())
    }

    fn color_named(&self, text: &str) -> Result<Color> {
        let text = text.to_ascii_lowercase();
        if text.as_bytes()[0].is_ascii_digit() {
            let number = text.parse::<u32>().map_err(|_| NO_COLOR)?;
            return Ok(Color::Number(number as u8));
        }
        let normal = self.colors.names.get("normal");
        let normal = normal.map(|&at| &self.colors.groups[at]);
        Ok(match &text[..] {
            "none" => Color::None,
            "fg" | "foreground" => match normal.map(|normal| normal.fg) {
                Some(Color::Number(_)) => Color::Fore,
                _ => return Err(NO_NUMBER),
            },
            "bg" | "background" => match normal.map(|normal| normal.bg) {
                Some(Color::Number(_)) => Color::Back,
                _ => return Err("E420: BG color unknown"),
            },
            _ => {
                let known = NUMBERS.iter().find(|(name, ..)| *name == text);
                let (_, many, few) = known.ok_or(NO_COLOR)?;
                Color::Number(if self.colors.count <= 8 { *few } else { *many })
            }
        })
    }

    fn link(&mut self, rest: &[u8], whole: &[u8], default: bool, bang: bool) -> Result<()> {
        let names: Vec<&[u8]> = rest
            .split(u8::is_ascii_whitespace)
            .filter(|name| !name.is_empty())
            .collect();
        let &[from, to] = &names[..] else {
            let about = [b"\":highlight ", whole, b"\""].concat();
            return Err(self.blame(&about, if names.len() < 2 { FEW } else { MANY }));
        };
        let from = self.colors.group(&String::from_utf8_lossy(from));
        let to = match to.eq_ignore_ascii_case(b"none") {
            true => None,
            false => Some(self.colors.group(&String::from_utf8_lossy(to))),
        };
        let group = &mut self.colors.groups[from];
        if to.is_some() && !group.is_empty() && !bang {
            // One of the user's own stays, and a scheme has nothing to say about it.
            return match default || self.colors.reading {
                true => Ok(()),
                false => Err(HAS_SETTINGS),
            };
        }
        if default && group.link.is_some() {
            return Ok(());
        }
        group.link = to.filter(|to| *to != from);
        group.own = true;
        self.colors.stale = true;
        Ok(())
    }

    /// `:syntax`.
    pub(crate) fn syntax(&mut self, args: &[u8], out: &mut dyn Write) -> Result<()> {
        self.ensure_colors();
        let (part, rest) = word(args.trim_ascii_end());
        match part {
            b"" | b"list" => self.list_rules(rest, out),
            b"on" | b"enable" | b"reset" => {
                if part != b"enable" {
                    match self.scheme() {
                        Some(name) => {
                            // It gives the groups their looks again.
                            let _ = self.load_scheme(&name, out);
                        }
                        None => self.colors.reset(self.is_dark(), false),
                    }
                }
                if part == b"reset" {
                    self.recolor();
                    return Ok(());
                }
                self.colors.manual = false;
                self.events.bare.clear();
                self.recolor();
                if !std::mem::replace(&mut self.colors.on, true) {
                    self.filetype(b"on", out)?;
                    self.find_type(false, out)?;
                }
                self.set_variable(b"g:syntax_on", Value::Number(1))?;
                let kind = self.value("filetype").to_vec();
                if !kind.is_empty() {
                    self.set_text("syntax", kind);
                }
                self.load_syntax(out)
            }
            b"manual" => {
                self.colors.manual = true;
                if !std::mem::replace(&mut self.colors.on, true) {
                    self.filetype(b"on", out)?;
                }
                self.set_variable(b"g:syntax_on", Value::Number(1))
            }
            b"off" => {
                self.forget_variable(b"g:syntax_on");
                self.colors.on = false;
                self.drop_all_rules();
                self.recolor();
                Ok(())
            }
            b"clear" => self.clear_rules(rest),
            b"sync" => self.sync_rule(rest, out),
            _ => self.syntax_rule(part, rest, out),
        }
    }
    fn recolor(&mut self) {
        self.colors.stale = true;
        self.buffer.painted.borrow_mut().forget();
    }

    /// The language that the text is colored for.
    pub fn language(&self) -> Option<&str> {
        if !self.colors.on {
            return None;
        }
        if self.events.bare.contains(&self.number)
            || self.buffer.rules.as_ref().is_some_and(|rules| rules.alone)
        {
            return None;
        }
        let name = match self.value("syntax") {
            b"" | b"ON" | b"on" => self.value("filetype"),
            name => name,
        };
        let name = std::str::from_utf8(name).ok()?;
        (!name.is_empty() && name != "OFF").then_some(name)
    }

    /// `:match`, `:2match`, and `:3match`.
    pub(crate) fn match_command(&mut self, id: usize, args: &[u8]) -> Result<()> {
        self.ensure_colors();
        if !(1..=3).contains(&id) {
            return Err("E476: Invalid command");
        }
        let (group, rest) = word(args);
        let id = id as i64;
        if group.is_empty() || group.eq_ignore_ascii_case(b"none") {
            self.matches.retain(|own| own.id != id);
            return Ok(());
        }
        let bad = |editor: &mut Self| Err(editor.blame(args, BAD));
        let Some((&sign, body)) = rest.split_first() else {
            return bad(self);
        };
        let end = super::pattern::end(body, sign, self.flag("magic"));
        if body.get(end) != Some(&sign) {
            return bad(self);
        }
        self.matches.retain(|own| own.id != id);
        self.add_match(group, &body[..end], 10, Some(id)).map(drop)
    }
    /// Mark what a pattern matches. Returns the number of the mark.
    pub(crate) fn add_match(
        &mut self,
        group: &[u8],
        pattern: &[u8],
        priority: i64,
        id: Option<i64>,
    ) -> Result<i64> {
        self.ensure_colors();
        if self.colors.find(group).is_none() {
            return Err(self.blame(group, NO_NAME));
        }
        let re = Rc::new(self.compile(pattern, None)?);
        let id = self.fresh_id(id)?;
        self.insert_match(Match {
            id,
            group: group.to_vec(),
            priority,
            pattern: pattern.to_vec(),
            re: Some(re),
            places: Vec::new(),
            conceal: None,
        });
        Ok(id)
    }
}

/// Whether a color scheme comes with the editor.
fn is_known(name: &[u8]) -> bool {
    [&b"default"[..], b"desert", b"elflord", b"habamax", b"slate"].contains(&name)
}
/// The names of the color schemes that come with the editor.
pub(crate) const SCHEME_NAMES: [&str; 5] = ["default", "desert", "elflord", "habamax", "slate"];
/// The names of the groups, for a command line.
impl Colors {
    pub(crate) fn names(&self) -> impl Iterator<Item = &str> {
        self.groups.iter().map(|group| &group.name[..])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn shown(look: Look) -> String {
        let mut out = Vec::new();
        look.turn(&mut out);
        String::from_utf8(out).unwrap()
    }
    #[test]
    fn every_kind_and_part_has_a_group() {
        let mut colors = Colors {
            count: 256,
            ..Colors::default()
        };
        colors.reset(false, false);
        for name in KINDS.iter().map(|(_, name)| *name).chain(PARTS) {
            assert!(colors.find(name.as_bytes()).is_some(), "{name}");
        }
        assert_eq!(shown(colors.named(b"String")), "\x1b[31m");
        assert_eq!(shown(colors.named(b"Statement")), "\x1b[38;5;130m");
        colors.apply("dark", false);
        assert_eq!(shown(colors.named(b"Identifier")), "\x1b[1;96m");
    }
    #[test]
    fn a_column_that_is_on_no_screen_is_none() {
        let most = isize::MAX;
        let named = format!("+{most},-{most},+2,7,{most}");
        let found = columns(named.as_bytes(), 1).unwrap();
        assert_eq!(found, [2, 6, most as usize - 1]);
        assert_eq!(columns(b"-1,3", usize::MAX), Some(vec![2]));
    }
    #[test]
    fn colors_have_names() {
        assert_eq!(rgb("Dark Orange"), Some(0xff8c00));
        assert_eq!(rgb("grey50"), Some(0x7f7f7f));
        assert_eq!(rgb("#1c1C1c"), Some(0x1c1c1c));
        assert_eq!(rgb("#fff"), None);
    }
}
