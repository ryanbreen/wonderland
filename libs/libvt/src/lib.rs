#![no_std]

extern crate alloc;
use alloc::{boxed::Box, collections::{BTreeMap, VecDeque}, format, string::String, sync::Arc, vec, vec::Vec};

mod composed;
mod grid;
mod pane;
mod screen;
mod sixel;
mod rewrap;

use grid::Grid;
pub use pane::{is_regional, joins, unwritten, used, widens, Drawn, Main, Notice, Rare, Rows, Strip, MARKS};
pub use sixel::{Picture, POINTS};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Color { pub r: u8, pub g: u8, pub b: u8 }
impl Color {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self { Self { r, g, b } }
}

/// Lines scrolled off the main screen, oldest first.
#[derive(Default)]
pub struct Scrollback { pub lines: VecDeque<Vec<Cell>> }

pub const BG_COLOR: Color = Color::rgb(30, 30, 40);
pub const FG_COLOR: Color = Color::rgb(204, 204, 204);

// The eight base ANSI colors (SGR 30-37 and 40-47, indexed colors 0-7), our own
// palette. The rule:
// - Black, yellow, blue, and white take the desktop theme's own tone in that hue
//   (Breenix's libbui `Theme::dark()`): `Color::BLACK`,
//   `focus_ring` (255, 200, 60), `accent` (70, 130, 220), and `text_secondary`
//   (180, 180, 180).
// - Red, green, cyan, and magenta take the accent's HSL saturation (0.682) and
//   lightness (0.569) at the slot's own hue: 0, 120, 180, and 300 degrees.
// - A color other than black that is under 4.5:1 against BG_COLOR is lightened in
//   steps of 0.01 HSL lightness, keeping hue and saturation, until it reaches
//   4.5:1. Red took 5 steps, from (220, 70, 70), and blue 2, from the accent.
// Each comment gives the WCAG 2 contrast ratio against BG_COLOR (30, 30, 40).
// Black is the one color under 4.5:1: it is meant as a background, not as text.
// The bright colors (SGR 90-97, indexed 8-15) add 60 to each channel, saturating.
const ANSI_COLORS: [Color; 8] = [
    Color::rgb(0, 0, 0),       // 0: black    1.27:1
    Color::rgb(224, 91, 91),   // 1: red      4.57:1
    Color::rgb(70, 220, 70),   // 2: green    9.11:1
    Color::rgb(255, 200, 60),  // 3: yellow  10.68:1
    Color::rgb(79, 136, 222),  // 4: blue     4.65:1
    Color::rgb(220, 70, 220),  // 5: magenta  4.68:1
    Color::rgb(70, 220, 220),  // 6: cyan     9.86:1
    Color::rgb(180, 180, 180), // 7: white    7.97:1
];

#[derive(Clone, Copy, PartialEq)]
pub struct Cell {
    pub ch: char,
    /// With `RAW` the undecodable byte that is here, and with `MARKED` the place of the marks
    /// over the character in `Marks`. In a pane it is the place of a `Rare`.
    more: u16,
    pub fg: Color,
    pub bg: Color,
    pub bold: bool,
    pub underline: bool,
    pub inverse: bool,
    /// The bits below. A cell has 16 bytes, and a history has many cells.
    flags: u8,
}

const ITALIC: u8 = 1;
const STRUCK: u8 = 2;
const BLINK: u8 = 4;
const RAW: u8 = 8;
const MARKED: u8 = 16;
/// In the last cell of a row: its text goes on in the next one, which began only because this one was full.
const WRAPS: u8 = 32;
/// The same cell has no text: a wide character had no place in it.
const SPACER: u8 = 64;

impl Cell {
    /// An empty place in the default colors.
    pub const fn blank() -> Self {
        Self { ch: ' ', more: 0, fg: FG_COLOR, bg: BG_COLOR, bold: false, underline: false, inverse: false, flags: 0 }
    }

    pub fn italic(&self) -> bool { self.flags & ITALIC != 0 }
    pub fn struck(&self) -> bool { self.flags & STRUCK != 0 }
    pub fn blinks(&self) -> bool { self.flags & BLINK != 0 }

    /// An undecodable byte, distinct from a valid scalar of the same value.
    pub fn raw_byte(&self) -> Option<u8> { (self.flags & RAW != 0).then_some(self.more as u8) }

    /// Whether nothing was ever put here, as far as one can see.
    fn is_blank(&self) -> bool { self.is_plain_space() && self.bg == BG_COLOR }

    /// Whether only a background can be seen here.
    fn is_plain_space(&self) -> bool { self.ch == ' ' && self.flags == 0 && !self.underline && !self.inverse }

    /// Whether it has a character that takes the next cell too.
    fn is_wide(&self) -> bool { !self.ch.is_ascii() && self.flags & RAW == 0 && bu_locale::wcwidth(self.ch) == 2 }

    /// Take a wide character away, the other half of which is lost.
    fn cut_wide(&mut self) {
        if self.is_wide() {
            self.ch = ' ';
            self.flags &= !MARKED;
        }
    }

    /// Display U+FFFD for undecodable bytes and retain the originals for captures.
    pub fn display_char(&self) -> char {
        if self.flags & RAW != 0 { char::REPLACEMENT_CHARACTER } else { self.ch }
    }
}

/// What the pen writes with. One of the 256 colors is looked up at each graphic, since a program can
/// change it (OSC 4 and 104) while the pen has it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Ink {
    /// What the terminal has without a color.
    #[default]
    Default,
    /// One of the eight colors (SGR 30 to 37), or 8 more for its bright form (SGR 90 to 97).
    Basic(u8),
    /// One of the 256 colors (SGR 38;5).
    Indexed(u8),
    Fixed(Color),
}

/// How the next graphics look (SGR).
#[derive(Clone, Copy)]
struct Pen {
    fg: Ink,
    bg: Ink,
    bold: bool,
    faint: bool,
    underline: bool,
    inverse: bool,
    hidden: bool,
    /// `ITALIC`, `STRUCK`, and `BLINK`.
    flags: u8,
    overline: bool,
    /// The kind of underline (SGR 4:n).
    line: u8,
    /// The color of the underline, and the link of the text (OSC 8).
    rare: Rare,
    /// The place of `rare` in the pane.
    place: u16,
}

const NOTHING_RARE: Rare = Rare {
    marks: ['\0'; pane::MARKS], line_ink: Ink::Default, line: 0, overline: false, hidden: false, continues: false, link: 0, picture: 0, piece: 0,
};

impl Pen {
    const PLAIN: Self = Self {
        fg: Ink::Default, bg: Ink::Default,
        bold: false, faint: false, underline: false, inverse: false, hidden: false, flags: 0,
        overline: false, line: 0, rare: NOTHING_RARE, place: 0,
    };
}

/// The marks over letters that Unicode has no single character for, one or two to a letter. A cell
/// has the place of its own here, and the second one is NUL if there is only one.
#[derive(Default)]
struct Marks {
    list: Vec<[char; 2]>,
    places: BTreeMap<[char; 2], u16>,
}

impl Marks {
    /// More different ones than a text has, in at most about 100 KB.
    const MOST: usize = 4096;

    fn place(&mut self, marks: [char; 2]) -> Option<u16> {
        if let Some(&place) = self.places.get(&marks) { return Some(place); }
        if self.list.len() == Self::MOST { return None; }
        let place = self.list.len() as u16;
        self.list.push(marks);
        self.places.insert(marks, place);
        Some(place)
    }
}

/// Which of the sets G0 and G1 have DEC's special graphics, and whether G1 is in use.
///
/// G1 has them from the start: the entry `bterm` of terminfo turns to them with SO alone.
#[derive(Clone, Copy)]
struct Charsets {
    graphics: [bool; 4],
    shifted: u8,
}

impl Charsets {
    const START: Self = Self { graphics: [false, true, false, false], shifted: 0 };
    /// Both sets have letters, until a program turns to the graphics.
    const PLAIN: Self = Self { graphics: [false; 4], shifted: 0 };

    fn draws(&self) -> bool { self.graphics[usize::from(self.shifted)] }
}

/// The special graphics from `_` to `~` (VT100 User Guide, table 3-9).
const SPECIAL_GRAPHICS: [char; 32] = [
    ' ', '\u{25c6}', '\u{2592}', '\u{2409}', '\u{240c}', '\u{240d}', '\u{240a}', '\u{b0}', '\u{b1}', '\u{2424}', '\u{240b}',
    '\u{2518}', '\u{2510}', '\u{250c}', '\u{2514}', '\u{253c}', '\u{23ba}', '\u{23bb}', '\u{2500}', '\u{23bc}', '\u{23bd}',
    '\u{251c}', '\u{2524}', '\u{2534}', '\u{252c}', '\u{2502}', '\u{2264}', '\u{2265}', '\u{3c0}', '\u{2260}', '\u{a3}', '\u{b7}',
];

/// What DECSC saves.
#[derive(Clone, Copy)]
struct SavedCursor {
    x: usize,
    /// Its row on the screen. It is negative while a shorter window has the row in the history.
    y: isize,
    pen: Pen,
    charsets: Charsets,
    autowrap: bool,
    pending_wrap: bool,
    origin: bool,
}

impl Default for SavedCursor {
    fn default() -> Self {
        Self { x: 0, y: 0, pen: Pen::PLAIN, charsets: Charsets::START, autowrap: true, pending_wrap: false, origin: false }
    }
}

struct MainScreen {
    cells: Grid,
    cursor: SavedCursor,
    saved_cursor: SavedCursor,
    scroll_top: usize,
    scroll_bottom: usize,
}

// Controls of ECMA-48, section 8.3.
const BEL: u8 = 0x07;
const BS: u8 = 0x08;
const HT: u8 = 0x09;
const LF: u8 = 0x0a;
const VT: u8 = 0x0b;
const FF: u8 = 0x0c;
const CR: u8 = 0x0d;
const SO: u8 = 0x0e;
const SI: u8 = 0x0f;
const CAN: u8 = 0x18;
const SUB: u8 = 0x1a;
const ESC: u8 = 0x1b;
const DEL: u8 = 0x7f;

/// Parameters that a control sequence can have, the greatest value of one, and the bytes
/// that it can have after `ESC [`. ECMA-48 sets no limits: these are ours.
const CSI_PARAMETERS: usize = 16;
const CSI_GREATEST: u16 = 9999;
const CSI_BYTES: usize = 255;

/// The bytes that are kept of a control string, and the titles that a program can put aside.
const STRING_BYTES: usize = 512;
/// A pane's can be a whole text for the clipboard, or a picture for the terminal outside.
const PANE_STRING_BYTES: usize = 1 << 20;
/// A picture can be longer.
const PICTURE_BYTES: usize = 1 << 24;
const TITLES: usize = 10;

/// A control sequence (ECMA-48, section 5.4) as far as it has been read.
#[derive(Clone, Copy)]
struct ControlSequence {
    parameters: [u16; CSI_PARAMETERS],
    /// The parameter that digits go to.
    last: usize,
    /// One bit for each parameter that came after a `:`, as a part of the one before it.
    parts: u16,
    bytes: usize,
    /// The first byte if it is one of `<`, `=`, `>`, and `?`, which begin private sequences.
    private: u8,
    /// The byte before the final one if it is no parameter.
    intermediate: u8,
    /// It has something that is not understood, so it is only read to its end.
    ignored: bool,
}

impl ControlSequence {
    const EMPTY: Self =
        Self { parameters: [0; CSI_PARAMETERS], last: 0, parts: 0, bytes: 0, private: 0, intermediate: 0, ignored: false };

    /// Take a byte before the final one.
    fn push(&mut self, byte: u8) {
        match byte {
            b'0'..=b'9' if self.intermediate == 0 => {
                let value = &mut self.parameters[self.last];
                *value = value.saturating_mul(10).saturating_add(u16::from(byte - b'0')).min(CSI_GREATEST);
            }
            b';' | b':' if self.last + 1 < CSI_PARAMETERS && self.intermediate == 0 => {
                self.last += 1;
                self.parts |= u16::from(byte == b':') << self.last;
            }
            b'<'..=b'?' if self.bytes == 0 => self.private = byte,
            b' '..=b'/' if self.intermediate == 0 => self.intermediate = byte,
            _ => self.ignored = true,
        }
        self.bytes = self.bytes.saturating_add(1);
    }

    fn parameters(&self) -> &[u16] { &self.parameters[..=self.last] }

    /// How many parameters belong to the one at `index`, which counts too.
    fn parts(&self, index: usize) -> usize {
        1 + (index + 1..=self.last).take_while(|i| self.parts >> i & 1 != 0).count()
    }

    /// A count or a position, for which nothing and 0 both mean 1.
    fn count(&self, index: usize) -> usize { usize::from(self.parameters[index]).max(1) }
}

/// What the next byte belongs to.
#[derive(Clone, Copy)]
enum Parser {
    Text,
    Escape,
    /// An escape sequence with an intermediate byte, the first of which this is.
    Intermediate(u8),
    Control(ControlSequence),
    /// A control string, which this byte began after an ESC (ECMA-48, section 5.6).
    String(u8),
    /// The same, right after an ESC that may end it.
    StringEscape(u8),
}

/// A terminal: a grid of cells, and the parser of the bytes that change it.
///
/// It follows ECMA-48, DEC's manuals, and the page XTerm Control Sequences.
pub struct TermEmu {
    cols: usize,
    rows: usize,
    /// The screen that is shown, row by row.
    cells: Grid,
    cursor_x: usize,
    cursor_y: usize,
    /// The last graphic filled the last column, where the cursor stays. With autowrap the next
    /// one begins a new row.
    pending_wrap: bool,
    pen: Pen,
    charsets: Charsets,
    /// The last graphic, which REP repeats.
    last_graphic: char,
    /// The first and the last row that scroll.
    scroll_top: usize,
    scroll_bottom: usize,
    /// The first and the last column of them (DECSLRM), which are all of them if a program does not
    /// ask for these margins (DECLRMM).
    left: usize,
    right: usize,
    side_margins: bool,
    /// Places are counted from the margins (DECOM).
    origin: bool,
    /// One for each column that the terminal ever had, so a stop outlasts a narrow window.
    tab_stops: Vec<bool>,
    saved_cursor: SavedCursor,
    /// The main screen while the alternate one is shown.
    main_screen: Option<MainScreen>,
    alternate: bool,
    autowrap: bool,
    /// New graphics move the ones after them (IRM).
    insert: bool,
    /// LF returns to the first column too (LNM).
    newline: bool,
    cursor_visible: bool,
    /// As `cursor_shape` gives it.
    cursor_shape: u8,
    cursor_blinks: bool,
    cursor_color: Option<Color>,
    /// The default colors change places (DECSCNM).
    reversed: bool,
    application_cursor_keys: bool,
    application_keypad: bool,
    /// With Num Lock on, the number pad types whatever a program asked for (1035).
    num_lock_types: bool,
    bracketed_paste: bool,
    /// The mode that says what a program hears of the pointer (1000, 1002, or 1003), or 0.
    mouse: u16,
    /// The numbers of a report are decimal (1006).
    decimal_mouse: bool,
    /// The cell of the last report, since a move within one is none.
    mouse_cell: (usize, usize),
    focus_reports: bool,
    /// The wheel is arrow keys on the alternate screen (1007).
    wheel_keys: bool,
    /// The 256 colors, once a program has set one.
    palette: Option<Box<[Color; 256]>>,
    marks: Marks,
    wide_cells: bool,
    parser: Parser,
    /// Where in the bytes of the last `feed` the sequence began that has not ended, if in them.
    sequence_at: Option<usize>,
    /// An unfinished UTF-8 character.
    utf8: [u8; 4],
    utf8_len: usize,
    /// What a control string has, and whether some of it did not fit.
    string: Vec<u8>,
    string_too_long: bool,
    title: String,
    titles: Vec<String>,
    view_offset: usize,
    scroll_generation: u64,
    screen_generation: u64,
    pub scrollback: Scrollback,
    /// Rows of the main screen below the last one, for which a shorter window has no place.
    below: Vec<Vec<Cell>>,
    /// Rows at the end of the history that no output put there, but a smaller window.
    lifted: usize,
    /// Answers to the program's questions, for the owner to send.
    pub replies: VecDeque<u8>,
    /// What the pane of a multiplexer has besides.
    pane: Option<Box<pane::Pane>>,
}

/// DA: a VT100 with the advanced video option.
const ATTRIBUTES: &str = "\x1b[?1;2c";

/// Every eighth column has a tab stop at the start, but not the first (VT100 User Guide).
fn usual_tab_stop(column: usize) -> bool { column != 0 && column % 8 == 0 }

/// Lines that the history keeps.
const HISTORY: usize = 1000;

/// A screen of another size with these rows, from the left. A longer one is cut.
fn resized<'a>(rows: impl Iterator<Item = &'a [Cell]>, new_cols: usize, new_rows: usize, wide_cells: bool, blank: Cell) -> Vec<Cell> {
    let mut result = vec![blank; new_cols * new_rows];
    for (new, old) in result.chunks_exact_mut(new_cols).zip(rows) {
        let width = old.len().min(new_cols);
        new[..width].copy_from_slice(&old[..width]);
        if wide_cells && width < old.len() { new[width - 1].cut_wide(); }
    }
    result
}

/// A color as X names it: `rgb:` and one to four hexadecimal digits for each part, or `#` and as
/// many for each (X(7), "Color Names").
fn parse_color(name: &[u8]) -> Option<Color> {
    let name = core::str::from_utf8(name).ok()?;
    let part = |digits: &str, scaled: bool| {
        if !(1..=4).contains(&digits.len()) || !digits.bytes().all(|b| b.is_ascii_hexdigit()) { return None; }
        let value = u32::from_str_radix(digits, 16).ok()?;
        let bits = 4 * digits.len() as u32;
        // After `rgb:` the greatest number is all of the part, and after `#` the digits are its first ones.
        Some(if scaled { (value * 255 / ((1 << bits) - 1)) as u8 } else { ((value << 16 >> bits) >> 8) as u8 })
    };
    if let Some(parts) = name.strip_prefix("rgb:") {
        let mut parts = parts.split('/').map(|digits| part(digits, true));
        let color = Color::rgb(parts.next()??, parts.next()??, parts.next()??);
        return parts.next().is_none().then_some(color);
    }
    let digits = name.strip_prefix('#').filter(|digits| digits.is_ascii() && digits.len() % 3 == 0)?;
    let n = digits.len() / 3;
    Some(Color::rgb(part(digits.get(..n)?, false)?, part(digits.get(n..2 * n)?, false)?, part(digits.get(2 * n..)?, false)?))
}

/// The length of the UTF-8 character that begins with this byte (RFC 3629, section 4).
fn utf8_length(first: u8) -> Option<usize> {
    match first {
        0xc2..=0xdf => Some(2),
        0xe0..=0xef => Some(3),
        0xf0..=0xf4 => Some(4),
        _ => None,
    }
}

/// Whether a byte can follow the ones before it. The second byte has a smaller range after
/// four of the first bytes, which leaves out long forms, surrogates, and what is past
/// U+10FFFF (RFC 3629, section 4).
fn utf8_continues(before: &[u8], byte: u8) -> bool {
    match before {
        [0xe0] => (0xa0..=0xbf).contains(&byte),
        [0xed] => (0x80..=0x9f).contains(&byte),
        [0xf0] => (0x90..=0xbf).contains(&byte),
        [0xf4] => (0x80..=0x8f).contains(&byte),
        _ => (0x80..=0xbf).contains(&byte),
    }
}

/// The letter that a letter and a mark make, if Unicode has one.
fn compose(letter: char, mark: char) -> Option<char> {
    let (l, m) = (u32::from(letter), u32::from(mark));
    // The syllables of Korean are counted, not listed (Unicode, section 3.12).
    if (0x1100..0x1113).contains(&l) && (0x1161..0x1176).contains(&m) {
        return char::from_u32(0xac00 + ((l - 0x1100) * 21 + m - 0x1161) * 28);
    }
    if (0xac00..0xd7a4).contains(&l) && (l - 0xac00) % 28 == 0 && (0x11a8..0x11c3).contains(&m) {
        return char::from_u32(l + m - 0x11a7);
    }
    let pair = (u16::try_from(l).ok()?, u16::try_from(m).ok()?);
    let at = composed::COMPOSED.binary_search_by_key(&pair, |&(letter, mark, _)| (letter, mark)).ok()?;
    char::from_u32(composed::COMPOSED[at].2.into())
}

impl TermEmu {
    /// A terminal that gives each graphic one cell.
    pub fn new(cols: usize, rows: usize) -> Self {
        let (cols, rows) = (cols.max(1), rows.max(1));
        let start = SavedCursor::default();
        Self {
            cols,
            rows,
            cells: Grid::new(cols * rows, Cell::blank()),
            cursor_x: start.x,
            cursor_y: 0,
            pending_wrap: start.pending_wrap,
            pen: start.pen,
            charsets: start.charsets,
            last_graphic: ' ',
            scroll_top: 0,
            scroll_bottom: rows - 1,
            left: 0,
            right: cols - 1,
            side_margins: false,
            origin: start.origin,
            tab_stops: (0..cols).map(usual_tab_stop).collect(),
            saved_cursor: start,
            main_screen: None,
            alternate: false,
            autowrap: start.autowrap,
            insert: false,
            newline: false,
            cursor_visible: true,
            cursor_shape: 0,
            cursor_blinks: false,
            cursor_color: None,
            reversed: false,
            application_cursor_keys: false,
            application_keypad: false,
            num_lock_types: true,
            bracketed_paste: false,
            mouse: 0,
            decimal_mouse: false,
            mouse_cell: (usize::MAX, 0),
            focus_reports: false,
            wheel_keys: true,
            palette: None,
            marks: Marks::default(),
            wide_cells: false,
            parser: Parser::Text,
            sequence_at: None,
            utf8: [0; 4],
            utf8_len: 0,
            string: Vec::new(),
            string_too_long: false,
            title: String::from("Terminal"),
            titles: Vec::new(),
            view_offset: 0,
            scroll_generation: 0,
            screen_generation: 0,
            scrollback: Scrollback::default(),
            below: Vec::new(),
            lifted: 0,
            replies: VecDeque::new(),
            pane: None,
        }
    }

    /// Use Unicode display widths on graphical terminals. Fixed-cell
    /// consoles keep one cell per graphic with the ordinary constructor.
    pub fn new_wide(cols: usize, rows: usize) -> Self {
        Self { wide_cells: true, ..Self::new(cols, rows) }
    }

    /// Change the size. The main screen and its history are wrapped again at the new width, and get their
    /// old look back at the old one. `Screen::resize` says which of the rows are on the screen then. The
    /// alternate screen only keeps the row of the cursor, and cuts long rows: its program draws it again.
    pub fn resize(&mut self, new_cols: usize, new_rows: usize) {
        let (cols, rows) = (new_cols.max(1), new_rows.max(1));
        let old_cols = self.cols;
        if (cols, rows) == (old_cols, self.rows) { return; }
        let mut here = self.cursor_state();
        if self.alternate {
            let up = (self.cursor_y + 1).saturating_sub(rows);
            self.cells = resized(self.cells.chunks_exact(old_cols).skip(up), cols, rows, self.wide_cells, Cell::blank()).into();
            // In a row of another width this cell does not say any more how the text goes on.
            if cols != old_cols { for row in self.cells.chunks_exact_mut(cols) { row[cols.min(old_cols) - 1].flags &= !(WRAPS | SPACER); } }
            here = SavedCursor { x: here.x.min(cols - 1), y: here.y - up as isize, pending_wrap: false, ..here };
            self.saved_cursor.y -= up as isize;
            // The next graphic has a place now in a row that was full, or its last one was cut.
            self.saved_cursor.pending_wrap &= cols == old_cols;
        }
        let (cells, cursor, saved) = match &mut self.main_screen {
            Some(main) => {
                (main.scroll_top, main.scroll_bottom) = (0, rows - 1);
                (&mut main.cells, &mut main.cursor, &mut main.saved_cursor)
            }
            None => (&mut self.cells, &mut here, &mut self.saved_cursor),
        };
        rewrap::Screen {
            history: &mut self.scrollback.lines, lifted: &mut self.lifted, cells, below: &mut self.below,
            cursor, saved, view_offset: &mut self.view_offset,
        }.resize(old_cols, cols, rows, self.wide_cells);
        (self.cols, self.rows) = (cols, rows);
        (self.scroll_top, self.scroll_bottom) = (0, rows - 1);
        (self.left, self.right) = (0, cols - 1);
        self.tab_stops.extend((self.tab_stops.len()..cols).map(usual_tab_stop));
        (self.cursor_x, self.cursor_y, self.pending_wrap) = (here.x, here.y as usize, here.pending_wrap);
    }

    /// Whether the text of a row of the view goes on in the next one, which began only because this one was full.
    pub fn view_wraps(&self, y: usize) -> bool {
        let history = self.scrollback.lines.len();
        let row = history - self.view_offset + y;
        let last = if row < history { self.scrollback.lines[row].last() } else { self.cells.get((row - history + 1) * self.cols - 1) };
        last.is_some_and(|cell| cell.flags & WRAPS & self.row_ends() != 0)
    }

    /// A cell of the live screen, from (0, 0) at the top left.
    pub fn cell(&self, x: usize, y: usize) -> &Cell {
        debug_assert!(x < self.cols, "column {x} of {}", self.cols);
        &self.cells[y * self.cols + x]
    }

    pub fn scroll_generation(&self) -> u64 { self.scroll_generation }
    pub fn screen_generation(&self) -> u64 { self.screen_generation }
    pub fn bracketed_paste(&self) -> bool { self.bracketed_paste }
    /// Rows above the live screen; 0 follows output.
    pub fn view_offset(&self) -> usize { self.view_offset }
    /// Positive deltas move toward older lines. Alternate screens have no history view.
    pub fn scroll_view(&mut self, delta: isize) {
        if self.alternate { return; }
        self.view_offset = self.view_offset.saturating_add_signed(delta).min(self.scrollback.lines.len());
    }
    /// View history and live cells together, clipping or padding old widths after resize.
    pub fn view_cell(&self, x: usize, y: usize) -> &Cell {
        static BLANK: Cell = Cell::blank();
        let history = self.scrollback.lines.len();
        let row = history - self.view_offset + y;
        if row < history { self.scrollback.lines[row].get(x).unwrap_or(&BLANK) }
        else { self.cell(x, row - history) }
    }
    /// A wide glyph's second column contributes no character to copied text.
    /// Check the current pair so overwriting either column cannot leave a stale marker.
    pub fn view_text_char(&self, x: usize, y: usize) -> Option<char> {
        let cell = self.view_cell(x, y);
        let ch = cell.display_char();
        if cell.flags & SPACER & self.row_ends() != 0 { return None; }
        if self.wide_cells && ch == ' ' && x > 0 && bu_locale::wcwidth(self.view_cell(x - 1, y).ch) == 2 {
            None
        } else {
            Some(ch)
        }
    }

    /// The marks over the character of a cell, which no character of Unicode has together with it.
    pub fn marks(&self, cell: &Cell) -> &[char] {
        if cell.flags & MARKED == 0 || self.pane.is_some() { return &[]; }
        match self.marks.list.get(usize::from(cell.more)) {
            Some([first, '\0']) => core::slice::from_ref(first),
            Some(both) => both,
            None => &[],
        }
    }

    pub fn cursor(&self) -> (usize, usize) { (self.cursor_x, self.cursor_y) }
    pub fn alternate_screen(&self) -> bool { self.alternate }
    pub fn title(&self) -> &str { &self.title }
    /// The title that the window has without its programs, which one that puts it aside gets back.
    pub fn set_title(&mut self, title: &str) { self.title = String::from(title); }
    pub fn application_cursor_keys(&self) -> bool { self.application_cursor_keys }
    /// Whether the number pad's keys that type something send their codes (DECKPAM) in its place.
    /// A program that asks for them, as each does that sends `smkx` of `xterm-256color`, gets them
    /// only without Num Lock.
    pub fn keypad_codes(&self, num_lock: bool) -> bool { self.application_keypad && !(num_lock && self.num_lock_types) }
    pub fn cursor_visible(&self) -> bool { self.cursor_visible }
    /// What the cursor looks like (DECSCUSR): 1 is a block, 2 a line below, 3 a line before the
    /// character, and 0 what no program chose. That is to be a line below too: a program that asks
    /// for the style is told so, and sets it again at its end.
    pub fn cursor_shape(&self) -> u8 { self.cursor_shape }
    pub fn cursor_blinks(&self) -> bool { self.cursor_blinks }
    pub fn cursor_color(&self) -> Option<Color> { self.cursor_color }
    /// Whether text without colors of its own has `FG_COLOR` behind it.
    pub fn reversed(&self) -> bool { self.reversed }
    /// Whether the program has the pointer: what the buttons do is for `mouse`.
    pub fn takes_mouse(&self) -> bool { self.mouse != 0 }

    /// Tell the program what the pointer did in a cell, if it asked to hear of that. `event` is
    /// xterm's number: the button (0 left, 1 middle, 2 right, or 3 for a move without one), and 4
    /// more with Shift, 8 with Alt, 16 with Control, 32 for a move, and 64 for the wheel.
    pub fn mouse(&mut self, event: u8, released: bool, x: usize, y: usize) {
        let moved = event & 32 != 0;
        let heard = match self.mouse {
            0 => false,
            1000 => !moved,
            1002 => !moved || event & 3 != 3,
            _ => true,
        };
        if !heard || moved && self.mouse_cell == (x, y) { return; }
        self.mouse_cell = (x, y);
        if self.decimal_mouse {
            return self.reply(&format!("\x1b[<{event};{};{}{}", x + 1, y + 1, if released { 'm' } else { 'M' }));
        }
        // The first form has a byte for each number, and none that says which button went up. A
        // place that a byte cannot say is not reported.
        let event = if released { event | 3 } else { event };
        if let (Some(event), Ok(x), Ok(y)) = (event.checked_add(32), u8::try_from(x + 33), u8::try_from(y + 33)) {
            self.replies.extend([ESC, b'[', b'M', event, x, y]);
        }
    }

    /// Turn the wheel `up` steps, or down, and `right` ones, over a cell. The program hears of it as
    /// `modifiers` say, or gets arrow keys on the alternate screen. Else nothing happens, and the
    /// answer is false: the wheel is for the history.
    pub fn wheel(&mut self, up: i32, right: i32, modifiers: u8, x: usize, y: usize) -> bool {
        // More than this in one turn is no wheel.
        const MOST: u32 = 100;
        const ROWS: usize = 3;
        let steps = |n: i32, more: u8, less: u8| (if n > 0 { more } else { less }, n.unsigned_abs().min(MOST) as usize);
        let (vertical, rows) = steps(up, 64, 65);
        let (sideways, columns) = steps(right, 67, 66);
        if self.takes_mouse() {
            for event in core::iter::repeat_n(vertical, rows).chain(core::iter::repeat_n(sideways, columns)) {
                self.mouse(event | modifiers, false, x, y);
            }
        } else if self.alternate && self.wheel_keys {
            let arrow = [ESC, if self.application_cursor_keys { b'O' } else { b'[' }, if up > 0 { b'A' } else { b'B' }];
            self.replies.extend(core::iter::repeat_n(arrow, rows * ROWS).flatten());
        } else {
            return false;
        }
        true
    }

    /// Tell the program that its terminal has the keyboard now, or lost it, if it asked.
    pub fn focus(&mut self, gained: bool) {
        if self.focus_reports { self.reply(if gained { "\x1b[I" } else { "\x1b[O" }); }
    }

    pub fn size(&self) -> (usize, usize) { (self.cols, self.rows) }
    pub fn feed(&mut self, bytes: &[u8]) {
        if !bytes.is_empty() { self.view_offset = 0; }
        let mut rest = bytes;
        self.sequence_at = None;
        while let Some((&byte, after)) = rest.split_first() {
            let graphics = match self.parser {
                Parser::Text if self.utf8_len == 0 => rest.iter().take_while(|b| matches!(b, b' '..=b'~')).count(),
                _ => 0,
            };
            if graphics == 0 {
                if byte == ESC && matches!(self.parser, Parser::Text) { self.sequence_at = Some(bytes.len() - rest.len()); }
                self.feed_byte(byte);
                rest = after;
            } else {
                let (text, after) = rest.split_at(graphics);
                self.put_ascii(text);
                rest = after;
            }
        }
    }

    fn feed_byte(&mut self, byte: u8) {
        match &mut self.parser {
            Parser::Text => self.text_byte(byte),
            Parser::Control(sequence) if (b' '..=b'?').contains(&byte) => sequence.push(byte),
            _ if matches!(byte, CAN | SUB) => self.parser = Parser::Text,
            Parser::String(first) => match byte {
                BEL if *first == b']' => self.end_string(b']', "\x07"),
                ESC => self.parser = Parser::StringEscape(*first),
                _ => self.string_byte(byte),
            },
            Parser::StringEscape(first) => match byte {
                b'\\' => {
                    let first = *first;
                    self.end_string(first, "\x1b\\");
                }
                ESC if *first == b'P' && self.pane.is_some() && self.string.starts_with(b"tmux;") => {
                    self.parser = Parser::String(b'P');
                    self.string_byte(ESC);
                }
                // An ESC gives up what is not complete, and begins another sequence (VT100 User
                // Guide, chapter 3, "Control Characters"). This one may be the end after all.
                ESC => {}
                _ => self.escape(byte),
            },
            // A control in a sequence does what it does outside of it, and the sequence goes on
            // (the same chapter). An ESC begins another.
            _ if byte < b' ' => self.text_byte(byte),
            _ if byte == DEL => {}
            Parser::Escape => self.escape(byte),
            Parser::Intermediate(first) => {
                let first = *first;
                if byte >= b'0' { self.designate(first, byte); }
            }
            Parser::Control(sequence) if byte.is_ascii() => {
                let sequence = *sequence;
                self.parser = Parser::Text;
                if !sequence.ignored && sequence.bytes < CSI_BYTES { self.control(byte, &sequence); }
            }
            Parser::Control(sequence) => sequence.push(byte),
        }
    }

    /// Select a character set (ECMA-35), or fill the screen to see its edges (DECALN). Other
    /// sequences with an intermediate byte do nothing.
    fn designate(&mut self, first: u8, set: u8) {
        self.parser = Parser::Text;
        match first {
            b'(' => self.charsets.graphics[0] = set == b'0',
            b')' => self.charsets.graphics[1] = set == b'0',
            b'*' | b'+' if self.is_screen() => self.charsets.graphics[usize::from(first - b'(')] = set == b'0',
            b'#' if set == b'8' => {
                self.screen_generation = self.screen_generation.wrapping_add(1);
                self.cells.fill(Cell { ch: 'E', ..Cell::blank() });
                self.forget_below();
                (self.scroll_top, self.scroll_bottom) = (0, self.rows - 1);
                (self.left, self.right) = (0, self.cols - 1);
                self.home();
            }
            _ => {}
        }
    }

    /// A byte outside of any sequence: a control, or a part of a character.
    fn text_byte(&mut self, byte: u8) {
        if self.utf8_len != 0 {
            if utf8_continues(&self.utf8[..self.utf8_len], byte) {
                self.utf8[self.utf8_len] = byte;
                self.utf8_len += 1;
                if utf8_length(self.utf8[0]) == Some(self.utf8_len) {
                    let character = core::str::from_utf8(&self.utf8[..self.utf8_len]).ok().and_then(|s| s.chars().next());
                    self.utf8_len = 0;
                    self.put_char(character.unwrap_or(char::REPLACEMENT_CHARACTER));
                }
                return;
            }
            // The byte broke the character off, and still counts itself.
            self.finish_utf8();
        }
        match byte {
            b' '..=b'~' => self.put_ascii(&[byte]),
            LF | VT | FF => {
                self.index(false);
                if self.newline { self.cursor_x = self.first_column(); }
            }
            CR => self.move_to(self.first_column(), self.cursor_y),
            BS => self.move_to(self.column_left(1), self.cursor_y),
            HT if self.pending_wrap && self.pane.is_some() => {}
            HT => {
                let stop = (self.cursor_x + 1..self.cols).find(|&x| self.tab_stops[x]);
                self.move_to(stop.unwrap_or(self.cols).min(self.end_column() - 1), self.cursor_y);
            }
            SO | SI => self.charsets.shifted = u8::from(byte == SO),
            ESC => self.parser = Parser::Escape,
            BEL => self.notify(Notice::Bell),
            0..=0x1f | DEL => {}
            _ if utf8_length(byte).is_some() => {
                self.utf8[0] = byte;
                self.utf8_len = 1;
            }
            _ if self.wide_cells => self.put_graphic(char::from(byte), Some(byte)),
            _ => self.put_char(char::REPLACEMENT_CHARACTER),
        }
    }

    /// The byte after ESC.
    fn escape(&mut self, byte: u8) {
        self.parser = Parser::Text;
        if self.is_screen() && self.escape_screen(byte) { return; }
        match byte {
            b'[' => self.parser = Parser::Control(ControlSequence::EMPTY),
            // DCS, SOS, OSC, PM, and APC.
            b'P' | b'X' | b']' | b'^' | b'_' => {
                self.string.clear();
                self.string_too_long = false;
                self.parser = Parser::String(byte);
            }
            b' '..=b'/' => self.parser = Parser::Intermediate(byte),
            // IND, NEL, RI, HTS, and DECID.
            b'D' => self.index(false),
            b'E' => {
                self.index(false);
                self.cursor_x = self.first_column();
            }
            b'M' => self.index(true),
            b'H' => self.tab_stops[self.cursor_x] = true,
            b'7' => self.saved_cursor = self.cursor_state(),
            b'8' => self.restore_cursor(self.saved_cursor),
            b'Z' => self.reply(self.attributes()),
            b'c' => self.reset(),
            // DECKPAM and DECKPNM.
            b'=' | b'>' => self.application_keypad = byte == b'=',
            b'k' if self.pane.is_some() => {
                self.string.clear();
                self.string_too_long = false;
                self.parser = Parser::String(byte);
            }
            // HP's Memory Lock, for the rows above the cursor, and Unlock.
            b'l' if self.cursor_y < self.scroll_bottom => self.scroll_top = self.cursor_y,
            b'm' => self.scroll_top = 0,
            _ => {}
        }
    }

    /// Carry out a control sequence. The names are ECMA-48's, DEC's, and xterm's.
    fn control(&mut self, last: u8, sequence: &ControlSequence) {
        let first = sequence.parameters[0];
        match (sequence.private, sequence.intermediate, last) {
            _ if self.is_screen() && self.control_screen(last, sequence) => return,
            (0, 0, b'm') => return self.select_rendition(sequence),
            _ if self.pane.is_some() && self.control_pane(last, sequence) => return,
            // Only SGR has parameters in parts.
            _ if sequence.parts != 0 => return,
            (0, 0, _) => {}
            (b'?', 0, b'h' | b'l') => {
                for &mode in sequence.parameters() { self.private_mode(mode, last == b'h'); }
                return;
            }
            // Secondary DA: 41 is xterm, as the entry `xterm-256color` of terminfo has it (RV, rv).
            // From 277 on, programs send ?1006h for the mouse. XTVERSION. DECSTR. DECRQM.
            // The answer has the form of the question with more parameters. A program that sends
            // it back, as an echo does, gets no other one.
            (b'>', 0, b'c') if sequence.parameters() == [0] => return self.reply("\x1b[>41;300;0c"),
            (b'>', 0, b'q') if first == 0 => return self.reply("\x1bP>|libvt\x1b\\"),
            (0, b'!', b'p') => return self.soft_reset(),
            // DECSCUSR.
            (0, b' ', b'q') if first <= 6 => {
                self.cursor_shape = first.div_ceil(2) as u8;
                self.cursor_blinks = first % 2 == 1;
                return;
            }
            (0 | b'?', b'$', b'p') => {
                let private = sequence.private == b'?';
                let state = match if private { self.has_private_mode(first) } else { self.has_mode(first) } {
                    None => 0,
                    Some(true) => 1,
                    Some(false) => 2,
                };
                return self.reply(&format!("\x1b[{}{first};{state}$y", if private { "?" } else { "" }));
            }
            _ => return,
        }
        let (x, y, n) = (self.cursor_x, self.cursor_y, sequence.count(0));
        match last {
            // CUP and HVP, CUU, CUD and VPR, CUF and HPR, CUB, CNL, CPL, CHA and HPA, and VPA.
            b'H' | b'f' => self.place(Some(sequence.count(1) - 1), Some(n - 1)),
            b'A' => self.move_to(x, self.row_above(n)),
            b'B' | b'e' => self.move_to(x, self.row_below(n)),
            b'C' | b'a' => self.move_to((x + n).min(self.end_column() - 1), y),
            b'D' => self.move_to(self.column_left(n), y),
            b'E' => self.move_to(self.first_column(), self.row_below(n)),
            b'F' => self.move_to(self.first_column(), self.row_above(n)),
            b'G' | b'`' => self.place(Some(n - 1), None),
            b'd' => self.place(None, Some(n - 1)),
            // CHT and CBT.
            b'I' => {
                for _ in 0..n.min(self.cols) { self.text_byte(HT); }
            }
            b'Z' => {
                // In origin mode the left margin stops the cursor, as in xterm.
                let first = if self.origin { self.first_column() } else { 0 };
                let stop = (first + 1..x).rev().filter(|&x| self.tab_stops[x]).nth(n - 1);
                self.move_to(stop.unwrap_or(first), y);
            }
            // REP.
            b'b' => {
                for _ in 0..n.min(self.cols * self.rows) { self.put_graphic(self.last_graphic, None); }
            }
            // ED and EL.
            b'J' => self.erase_display(first),
            b'K' => {
                let row = y * self.cols;
                let from = self.erased_from();
                self.pending_wrap &= first == 0;
                let erased = match first {
                    0 => row + from..row + self.cols,
                    1 => row..row + x + 1,
                    2 => row..row + self.cols,
                    _ => return,
                };
                self.cut_wide(erased.start);
                let blank = self.erased();
                self.cells[erased].fill(blank);
            }
            // IL and DL.
            b'L' | b'M' => {
                self.pending_wrap = false;
                if (self.scroll_top..=self.scroll_bottom).contains(&y) && self.within_sides() {
                    self.scroll_region(y, self.scroll_bottom, n, last == b'L');
                    self.cursor_x = self.left;
                }
            }
            // SU and SD. With more parameters SD is another function of xterm.
            b'S' => self.scroll_up(n),
            b'T' if sequence.last == 0 => self.scroll_region(self.scroll_top, self.scroll_bottom, n, true),
            // ICH, DCH, and ECH.
            b'@' | b'P' | b'X' => {
                self.pending_wrap = false;
                if last == b'X' || self.within_sides() { self.edit_characters(last, n); }
            }
            // DECSTBM.
            b'r' => {
                let bottom = match sequence.parameters[1] { 0 => self.rows, row => usize::from(row) };
                if n < bottom && bottom <= self.rows {
                    (self.scroll_top, self.scroll_bottom) = (n - 1, bottom - 1);
                    self.home();
                }
            }
            // DECSLRM.
            b's' if self.side_margins => {
                let right = match sequence.parameters[1] { 0 => self.cols, column => usize::from(column) };
                if n < right && right <= self.cols {
                    (self.left, self.right) = (n - 1, right - 1);
                    self.home();
                }
            }
            // TBC.
            b'g' => match first {
                0 => self.tab_stops[x] = false,
                3 => self.tab_stops.fill(false),
                _ => {}
            },
            // DSR.
            b'n' => match first {
                5 => self.reply("\x1b[0n"),
                6 => {
                    let (left, top) = if self.origin { (self.left, self.scroll_top) } else { (0, 0) };
                    self.reply(&format!("\x1b[{};{}R", y.saturating_sub(top) + 1, x.saturating_sub(left) + 1));
                }
                _ => {}
            },
            // DA.
            b'c' if first == 0 => self.reply(self.attributes()),
            // SM and RM.
            b'h' | b'l' => {
                for mode in sequence.parameters() {
                    match mode {
                        4 => self.insert = last == b'h',
                        20 => self.newline = last == b'h',
                        _ => {}
                    }
                }
            }
            // SCOSC and SCORC.
            b's' if sequence.bytes == 0 => self.saved_cursor = self.cursor_state(),
            b'u' if sequence.bytes == 0 => self.restore_cursor(self.saved_cursor),
            // XTWINOPS. The size in pixels is not known here.
            b't' => match sequence.parameters() {
                [14] => self.reply("\x1b[4;0;0t"),
                [18, ..] => self.reply(&format!("\x1b[8;{};{}t", self.rows, self.cols)),
                // Put the title of the window aside, and take it back.
                [22] | [22, 0 | 2, ..] if self.titles.len() < TITLES => self.titles.push(self.title.clone()),
                [23] | [23, 0 | 2, ..] => {
                    if let Some(title) = self.titles.pop() { self.title = title; }
                }
                _ => {}
            },
            _ => {}
        }
    }

    fn notify(&mut self, notice: Notice) {
        if let Some(pane) = &mut self.pane { pane.notices.push(notice); }
    }

    fn reply(&mut self, text: &str) { self.replies.extend(text.bytes()); }

    /// Put the cursor in a place, or as near to it as the screen reaches.
    fn move_to(&mut self, x: usize, y: usize) {
        self.cursor_x = x.min(self.cols - 1);
        self.cursor_y = y.min(self.rows - 1);
        self.pending_wrap = false;
    }

    /// Put the cursor in a column and a row that a program names. In origin mode they are counted from
    /// the margins, and the cursor stays between them.
    fn place(&mut self, x: Option<usize>, y: Option<usize>) {
        let (x, y) = if self.origin {
            (x.map(|x| (self.left + x).min(self.right)), y.map(|y| (self.scroll_top + y).min(self.scroll_bottom)))
        } else { (x, y) };
        self.move_to(x.unwrap_or(self.cursor_x), y.unwrap_or(self.cursor_y));
    }

    fn home(&mut self) { self.place(Some(0), Some(0)); }

    /// The column where a row begins: the left margin stops the cursor, if it is not before it.
    fn first_column(&self) -> usize { if self.cursor_x >= self.left { self.left } else { 0 } }

    /// The column after the last one that the cursor reaches: the right margin stops it, if it is not
    /// past it.
    fn end_column(&self) -> usize { if self.cursor_x <= self.right { self.right + 1 } else { self.cols } }

    /// The pane of a multiplexer counts from behind the last column where a full row leaves the cursor, so that
    /// a program that takes one letter back takes the last one.
    fn column_left(&self, n: usize) -> usize {
        let x = self.cursor_x + usize::from(self.pending_wrap && self.pane.is_some());
        x.saturating_sub(n).max(self.first_column())
    }

    fn within_sides(&self) -> bool { (self.left..=self.right).contains(&self.cursor_x) }

    /// The row that CUU reaches: the first one that scrolls stops it (VT510 Video Terminal
    /// Programmer Information).
    fn row_above(&self, n: usize) -> usize {
        self.cursor_y.saturating_sub(n).max(if self.cursor_y >= self.scroll_top { self.scroll_top } else { 0 })
    }

    fn row_below(&self, n: usize) -> usize {
        (self.cursor_y + n).min(if self.cursor_y <= self.scroll_bottom { self.scroll_bottom } else { self.rows - 1 })
    }

    fn has_mode(&self, mode: u16) -> Option<bool> {
        match mode {
            4 => Some(self.insert),
            20 => Some(self.newline),
            _ => None,
        }
    }

    fn has_private_mode(&self, mode: u16) -> Option<bool> {
        match mode {
            1 => Some(self.application_cursor_keys),
            5 => Some(self.reversed),
            6 => Some(self.origin),
            7 => Some(self.autowrap),
            12 => Some(self.cursor_blinks),
            25 => Some(self.cursor_visible),
            47 | 1047 | 1049 => Some(self.alternate),
            66 => Some(self.application_keypad),
            69 => Some(self.side_margins),
            1000 | 1002 | 1003 => Some(self.mouse == mode),
            1004 => Some(self.focus_reports),
            1006 => Some(self.decimal_mouse),
            1007 => Some(self.wheel_keys),
            1035 => Some(self.num_lock_types),
            2004 => Some(self.bracketed_paste),
            _ => None,
        }
    }

    fn private_mode(&mut self, mode: u16, on: bool) {
        match mode {
            1 => self.application_cursor_keys = on,
            5 => self.reversed = on,
            6 => {
                self.origin = on;
                self.home();
            }
            7 => {
                self.autowrap = on;
                self.pending_wrap = false;
            }
            12 => self.cursor_blinks = on,
            25 => self.cursor_visible = on,
            66 => self.application_keypad = on,
            69 => {
                self.side_margins = on;
                (self.left, self.right) = (0, self.cols - 1);
            }
            // Only 1049 saves the cursor, and puts it back.
            47 | 1047 => {
                let here = self.cursor_state();
                self.alternate_screen_mode(on);
                self.restore_cursor(here);
            }
            1048 if on => self.saved_cursor = self.cursor_state(),
            1048 => self.restore_cursor(self.saved_cursor),
            1049 => self.alternate_screen_mode(on),
            1000 | 1002 | 1003 => self.mouse = if on { mode } else { 0 },
            1004 => self.focus_reports = on,
            1006 => self.decimal_mouse = on,
            1007 => self.wheel_keys = on,
            1035 => self.num_lock_types = on,
            2004 => self.bracketed_paste = on,
            _ => {}
        }
    }

    /// The column from which the rest of a row is erased. When the row is full, its last graphic
    /// stays, and the next one still begins a new row: `grep --color` erases the rest of the row
    /// after each match, and a match can end in the last column.
    fn erased_from(&self) -> usize { self.cursor_x + usize::from(self.pending_wrap && self.autowrap) }

    fn erase_display(&mut self, part: u16) {
        let cursor = self.cursor_y * self.cols + self.cursor_x;
        let from = self.cursor_y * self.cols + self.erased_from();
        self.pending_wrap &= part == 0;
        let erased = match part {
            0 => from..self.cells.len(),
            1 => 0..cursor + 1,
            2 => 0..self.cells.len(),
            // The history, which is xterm's own. The screen stays.
            3 => {
                self.notify(Notice::ForgetHistory);
                self.scrollback.lines.clear();
                if let Some(pane) = &mut self.pane { pane.left.clear(); }
                self.lifted = 0;
                return;
            }
            _ => return,
        };
        if part != 1 { self.forget_below(); }
        if self.pane.is_some() && erased.len() == self.cells.len() { self.keep_cleared(); }
        if erased.start == 0 && part != 1 { self.part_from_above(0); }
        if erased.len() == self.cells.len() { self.screen_generation = self.screen_generation.wrapping_add(1); }
        self.cut_wide(erased.start);
        let blank = self.erased();
        self.cells[erased].fill(blank);
    }

    /// The rows that a smaller window has no place for are no part of the screen any more: what is next to
    /// them moved, or a program erased the rest of the screen. The ones above it stay in the history.
    fn forget_below(&mut self) {
        if !self.alternate {
            self.below.clear();
            self.lifted = 0;
        }
    }

    /// A space in the look of the pen. A cell has no faint or hidden text, only the colors that make it so.
    fn space(&self) -> Cell {
        let Pen { bold, faint, underline, inverse, hidden, flags, .. } = self.pen;
        if let Some(pane) = &self.pane { return pane.space(&self.pen); }
        let (fg, bg) = (self.shown(self.pen.fg, FG_COLOR), self.shown(self.pen.bg, BG_COLOR));
        let half = |a: u8, b: u8| ((u16::from(a) * 5 + u16::from(b) * 3) / 8) as u8;
        let fg = if hidden { bg } else if faint { Color::rgb(half(fg.r, bg.r), half(fg.g, bg.g), half(fg.b, bg.b)) } else { fg };
        // A terminal can draw bold text in a brighter color, which would show what is hidden.
        Cell { ch: ' ', more: 0, fg, bg, bold: bold && !hidden, underline, inverse, flags }
    }

    /// What an erased place shows: the background of the pen, and nothing else of its look.
    fn erased(&self) -> Cell {
        if let Some(pane) = &self.pane { return pane::erased(if pane.erases_plain { Ink::Default } else { self.pen.bg }); }
        Cell { bg: self.shown(self.pen.bg, BG_COLOR), ..Cell::blank() }
    }

    /// SGR.
    fn select_rendition(&mut self, sequence: &ControlSequence) {
        let parameters = sequence.parameters();
        let rare = |pen: &Pen| (pen.rare, pen.line, pen.overline, pen.hidden);
        let before = rare(&self.pen);
        let mut at = 0;
        while at < parameters.len() {
            let code = parameters[at];
            let parts = sequence.parts(at);
            let after = &parameters[at + 1..];
            at += parts;
            match code {
                // A link is no part of the look, and stays. The place is that of `before` until the end.
                0 => self.pen = Pen { rare: Rare { link: before.0.link, ..NOTHING_RARE }, place: self.pen.place, ..Pen::PLAIN },
                1 => self.pen.bold = true,
                2 => self.pen.faint = true,
                3 => self.pen.flags |= ITALIC,
                23 => self.pen.flags &= !ITALIC,
                5 | 6 => self.pen.flags |= BLINK,
                25 => self.pen.flags &= !BLINK,
                9 => self.pen.flags |= STRUCK,
                29 => self.pen.flags &= !STRUCK,
                22 => (self.pen.bold, self.pen.faint) = (false, false),
                // `4:0` is none, and the other kinds of lines are drawn as this one.
                4 => {
                    self.pen.line = if parts == 1 { 1 } else { after[0].min(5) as u8 };
                    self.pen.underline = self.pen.line != 0;
                }
                21 => (self.pen.underline, self.pen.line) = (true, 2),
                24 => (self.pen.underline, self.pen.line) = (false, 0),
                53 | 55 => self.pen.overline = code == 53,
                59 => self.pen.rare.line_ink = Ink::Default,
                7 | 27 => self.pen.inverse = code == 7,
                8 | 28 => self.pen.hidden = code == 8,
                39 => self.pen.fg = Pen::PLAIN.fg,
                49 => self.pen.bg = Pen::PLAIN.bg,
                38 | 48 | 58 => {
                    // In parts (ISO 8613-6), a color can have the number of its space before it.
                    let color = match (parts, after) {
                        (1, &[5, index, ..]) => {
                            at += 2;
                            u8::try_from(index).ok().map(Ink::Indexed)
                        }
                        (1, &[2, r, g, b, ..]) => {
                            at += 4;
                            Self::direct_color(r, g, b)
                        }
                        // The rest is the beginning of a color, or one of a kind that is
                        // not known, so nobody can say where it ends.
                        (1, _) => break,
                        (3, &[5, index, ..]) => u8::try_from(index).ok().map(Ink::Indexed),
                        (5, &[2, r, g, b, ..]) | (6.., &[2, _, r, g, b, ..]) => Self::direct_color(r, g, b),
                        _ => None,
                    };
                    match (code, color) {
                        (38, Some(color)) => self.pen.fg = color,
                        (48, Some(color)) => self.pen.bg = color,
                        // The underline has the color of the text here, but not in every pane.
                        (_, Some(color)) => self.pen.rare.line_ink = color,
                        _ => {}
                    }
                }
                30..=37 => self.pen.fg = Ink::Basic((code - 30) as u8),
                40..=47 => self.pen.bg = Ink::Basic((code - 40) as u8),
                90..=97 => self.pen.fg = Ink::Basic((code - 90 + 8) as u8),
                100..=107 => self.pen.bg = Ink::Basic((code - 100 + 8) as u8),
                _ => {}
            }
        }
        if rare(&self.pen) != before { self.settle_pen(); }
    }

    fn direct_color(r: u16, g: u16, b: u16) -> Option<Ink> {
        Some(Ink::Fixed(Color::rgb(u8::try_from(r).ok()?, u8::try_from(g).ok()?, u8::try_from(b).ok()?)))
    }

    /// Go to the next row if the last graphic filled its own.
    fn wrap(&mut self) {
        if core::mem::take(&mut self.pending_wrap) && self.autowrap {
            // Between margins at the sides a row is a piece of several texts.
            if self.pane.is_some() { self.continue_row(); } else if (self.first_column(), self.end_column()) == (0, self.cols) {
                self.cells[(self.cursor_y + 1) * self.cols - 1].flags |= WRAPS;
            }
            self.index(false);
            self.cursor_x = self.first_column();
        }
    }

    /// Go on after graphics that end before this column.
    fn advance_to(&mut self, x: usize) {
        let end = self.end_column();
        self.cursor_x = x.min(end - 1);
        self.pending_wrap = x >= end;
    }

    /// If a wide character's second half is at this index, take the character away: what
    /// changes the half would leave the other one.
    fn cut_wide(&mut self, at: usize) {
        if at % self.cols != 0 && self.wide_cells { self.cells[at - 1].cut_wide(); }
    }

    /// Put graphics of ASCII on the screen, as many at once as the row takes.
    fn put_ascii(&mut self, text: &[u8]) {
        let draws = self.charsets.draws();
        let graphic = |byte: u8| match byte {
            b'_'..=b'~' if draws => SPECIAL_GRAPHICS[usize::from(byte - b'_')],
            _ => char::from(byte),
        };
        let mut rest = text;
        while !rest.is_empty() {
            self.wrap();
            let (now, later) = rest.split_at(rest.len().min(self.end_column() - self.cursor_x));
            if self.insert { self.edit_characters(b'@', now.len()); }
            let start = self.cursor_y * self.cols + self.cursor_x;
            self.cut_wide(start);
            // The pen of a pane can have got another place in its list, because a row that is full went on.
            let style = self.space();
            for (cell, &byte) in self.cells[start..start + now.len()].iter_mut().zip(now) {
                *cell = Cell { ch: graphic(byte), ..style };
            }
            self.advance_to(self.cursor_x + now.len());
            rest = later;
        }
        self.last_graphic = text.last().map_or(' ', |&byte| graphic(byte));
    }

    /// Put a character on the screen, or add it to the one before it.
    fn put_char(&mut self, ch: char) {
        if self.pane.is_some() { return self.put_pane_char(ch); }
        match bu_locale::wcwidth(ch) {
            0 => self.add_mark(ch),
            // The controls of ISO 6429's second set, which UTF-8 text has no use for.
            _ if matches!(ch, '\u{80}'..='\u{9f}') => {}
            _ => self.put_graphic(ch, None),
        }
    }

    /// Turn the letter before the cursor into the one that it is with this mark, or keep the mark, and
    /// one more, to be drawn over it.
    fn add_mark(&mut self, mark: char) {
        // Characters without a width that are no marks: spaces, joiners, directions, and variations.
        if matches!(mark, '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}'
            | '\u{fe00}'..='\u{fe0f}' | '\u{feff}' | '\u{e0000}'..='\u{e0fff}') { return; }
        let row = self.cursor_y * self.cols;
        let Some(mut at) = (self.cursor_x + usize::from(self.pending_wrap)).checked_sub(1) else { return };
        if at > 0 && self.wide_cells && bu_locale::wcwidth(self.cells[row + at - 1].ch) == 2 { at -= 1; }
        let cell = &mut self.cells[row + at];
        if cell.flags & RAW != 0 { return; }
        let marks = match self.marks.list.get(usize::from(cell.more)).filter(|_| cell.flags & MARKED != 0) {
            None => [mark, '\0'],
            Some(&[first, '\0']) => [first, mark],
            Some(_) => return,
        };
        if let Some(letter) = compose(cell.ch, mark).filter(|_| cell.flags & MARKED == 0) {
            cell.ch = letter;
            self.last_graphic = letter;
        } else if let Some(place) = self.marks.place(marks) {
            cell.more = place;
            cell.flags |= MARKED;
        }
    }

    /// Fill the next cell, or the next two with a wide character. An undecodable byte comes as `raw_byte`.
    fn put_graphic(&mut self, ch: char, raw_byte: Option<u8>) {
        // What is no text leaves nothing behind in a pane.
        if raw_byte.is_some() && self.pane.is_some() { return; }
        let wide = self.wide_cells && raw_byte.is_none() && self.cols > 1 && (bu_locale::wcwidth(ch) == 2 || self.pane.is_some() && pane::is_regional(ch));
        self.wrap();
        if wide && self.cursor_x == self.end_column() - 1 {
            // Both halves have to be in one row: in the next one, or without autowrap at the end of this one.
            if self.autowrap {
                self.cells[self.cursor_y * self.cols + self.cursor_x].flags |= SPACER & self.row_ends();
                self.pending_wrap = true;
                self.wrap();
            } else {
                self.cursor_x -= 1;
            }
        }
        if self.insert { self.edit_characters(b'@', 1 + usize::from(wide)); }
        let style = self.space();
        let at = self.cursor_y * self.cols + self.cursor_x;
        self.cut_wide(at);
        self.cells[at] = match raw_byte {
            None => Cell { ch, ..style },
            Some(byte) => Cell { ch, more: byte.into(), flags: style.flags | RAW, ..style },
        };
        if wide { self.cells[at + 1] = style; }
        self.advance_to(self.cursor_x + 1 + usize::from(wide));
        if raw_byte.is_none() { self.last_graphic = ch; }
    }

    fn cursor_state(&self) -> SavedCursor {
        SavedCursor { x: self.cursor_x, y: self.cursor_y as isize, pen: self.pen, charsets: self.charsets,
            autowrap: self.autowrap, pending_wrap: self.pending_wrap, origin: self.origin }
    }

    fn restore_cursor(&mut self, saved: SavedCursor) {
        self.cursor_x = saved.x.min(self.cols - 1);
        self.cursor_y = usize::try_from(saved.y).unwrap_or(0).min(self.rows - 1);
        self.pen = saved.pen;
        self.charsets = saved.charsets;
        self.autowrap = saved.autowrap;
        self.origin = saved.origin;
        // It fell due at the margin of that time, which can be another now. `resize` ends it.
        self.pending_wrap = saved.pending_wrap;
    }

    fn alternate_screen_mode(&mut self, enabled: bool) {
        if enabled == self.alternate || self.pane.as_ref().is_some_and(|pane| !pane.alternate_allowed) { return; }
        self.screen_generation = self.screen_generation.wrapping_add(1);
        if enabled {
            let cursor = self.cursor_state();
            let blank = if self.pane.is_some() { pane::erased(Ink::Default) } else { Cell::blank() };
            self.main_screen = Some(MainScreen {
                cells: core::mem::replace(&mut self.cells, Grid::new(self.cols * self.rows, blank)),
                cursor, saved_cursor: self.saved_cursor,
                scroll_top: self.scroll_top, scroll_bottom: self.scroll_bottom,
            });
            self.saved_cursor = SavedCursor::default();
            self.pending_wrap = false;
            self.scroll_top = 0;
            self.scroll_bottom = self.rows - 1;
        } else if let Some(main) = self.main_screen.take() {
            self.cells = main.cells;
            self.restore_cursor(main.cursor);
            self.saved_cursor = main.saved_cursor;
            self.scroll_top = main.scroll_top;
            self.scroll_bottom = main.scroll_bottom;
        }
        self.alternate = enabled;
    }

    /// The flags in the last cell of a row that say how its text goes on. A pane keeps that in a `Rare`.
    fn row_ends(&self) -> u8 { if self.pane.is_some() { 0 } else { WRAPS | SPACER } }

    /// End the text of the row above this one with that row.
    fn part_from_above(&mut self, row: usize) {
        let ends = self.row_ends();
        let above = match (row * self.cols).checked_sub(1) {
            Some(last) => Some(&mut self.cells[last]),
            None if self.alternate => None,
            None => self.scrollback.lines.back_mut().and_then(|row| row.last_mut()),
        };
        if let Some(cell) = above { cell.flags &= !ends; }
    }

    fn scroll_region(&mut self, top: usize, bottom: usize, count: usize, down: bool) {
        self.part_from_above(top);
        self.move_rows(top, bottom, count, down);
    }

    fn move_rows(&mut self, top: usize, bottom: usize, count: usize, down: bool) {
        let n = count.min(bottom - top + 1);
        if n != 0 { self.scroll_generation = self.scroll_generation.wrapping_add(1); }
        self.forget_below();
        let start = top * self.cols;
        let end = (bottom + 1) * self.cols;
        let shift = n * self.cols;
        let blank = self.erased();
        // The text of the last row that moves down does not go on in what is below it then.
        if down && end - shift > start { self.cells[end - shift - 1].flags &= !self.row_ends(); }
        if (self.left, self.right) != (0, self.cols - 1) {
            for i in 0..=bottom - top {
                // The rows are taken in an order in which none is needed after it was written.
                let to = if down { bottom - i } else { top + i };
                let row = |y: usize| y * self.cols + self.left..y * self.cols + self.right + 1;
                if i + n > bottom - top { self.cells[row(to)].fill(blank); } else {
                    let from = row(if down { to - n } else { to + n });
                    self.cells.copy_within(from, row(to).start);
                }
            }
        } else if down {
            self.cells.copy_within(start..end - shift, start + shift);
            self.cells[start..start + shift].fill(blank);
        } else if shift < end && (start, end) == (0, self.cells.len()) {
            self.cells.advance(shift, blank);
        } else {
            self.cells.copy_within(start + shift..end, start);
            self.cells[end - shift..end].fill(blank);
        }
    }

    fn index(&mut self, reverse: bool) {
        self.pending_wrap = false;
        if reverse {
            if self.cursor_y == self.scroll_top {
                if self.within_sides() { self.scroll_region(self.scroll_top, self.scroll_bottom, 1, true); }
            } else { self.cursor_y = self.cursor_y.saturating_sub(1); }
        } else if self.cursor_y == self.scroll_bottom {
            if self.within_sides() { self.scroll_up(1); }
        } else { self.cursor_y = (self.cursor_y + 1).min(self.rows - 1); }
    }

    /// Scroll toward the top. What leaves the main screen there goes to the history.
    fn scroll_up(&mut self, count: usize) {
        let whole = (self.scroll_top, self.scroll_bottom) == (0, self.rows - 1);
        if !self.alternate && (whole || self.pane.is_some()) && (self.left, self.right) == (0, self.cols - 1) {
            for row in self.cells.chunks_exact(self.cols).take(self.scroll_bottom + 1).skip(self.scroll_top).take(count) {
                if let Some(pane) = &mut self.pane {
                    pane.left.push(pane::used(row));
                    continue;
                }
                // A narrower window can have made more rows of them.
                while self.scrollback.lines.len() >= HISTORY { self.scrollback.lines.pop_front(); }
                self.scrollback.lines.push_back(row.to_vec());
            }
            return self.move_rows(self.scroll_top, self.scroll_bottom, count, false);
        }
        self.scroll_region(self.scroll_top, self.scroll_bottom, count, false);
    }

    fn edit_characters(&mut self, cmd: u8, count: usize) {
        let start = self.cursor_y * self.cols + self.cursor_x;
        self.cut_wide(start);
        let end = self.cursor_y * self.cols + if cmd == b'X' { self.cols } else { self.end_column() };
        let n = count.min(end - start);
        let blank = self.erased();
        // A row that text moves in still goes on in the next one, unless its last cell is empty then.
        let goes_on = self.cells[end - 1].flags & WRAPS & self.row_ends();
        self.cells[end - 1].flags &= !self.row_ends();
        match cmd {
            b'@' => {
                self.cells.copy_within(start..end - n, start + n);
                self.cells[start..start + n].fill(blank);
                self.cells[end - 1].flags |= goes_on;
                // Only half of a wide character may have reached the last column.
                if self.wide_cells && self.cols > 1 { self.cells[end - 1].cut_wide(); }
            }
            b'P' => {
                self.cells.copy_within(start + n..end, start);
                self.cells[end - n..end].fill(blank);
            }
            b'X' => self.cells[start..start + n].fill(blank),
            _ => unreachable!(),
        }
    }

    /// End of stream or interruption of a partial UTF-8 character.
    pub fn finish_utf8(&mut self) {
        let len = core::mem::take(&mut self.utf8_len);
        if len == 0 { return; }
        if self.wide_cells {
            for i in 0..len {
                let b = self.utf8[i];
                self.put_graphic(char::from(b), Some(b));
            }
        } else {
            self.put_char('\u{fffd}');
        }
    }

    /// RIS (ECMA-48, VT100). Keep the display configuration and replies the
    /// owner has yet to send, and signal a new screen to observers such as bterm.
    fn reset(&mut self) {
        // The owner of a pane keeps the screen that goes.
        self.keep_cleared();
        *self = Self {
            replies: core::mem::take(&mut self.replies),
            wide_cells: self.wide_cells,
            screen_generation: self.screen_generation.wrapping_add(1),
            scroll_generation: self.scroll_generation,
            ..match self.pane.take() {
                None => Self::new(self.cols, self.rows),
                Some(pane) => Self { pane: Some(pane.after_reset()), ..Self::new_pane(self.cols, self.rows) },
            }
        };
    }

    /// DECSTR (VT510 Video Terminal Programmer Information, table 5-9), which leaves the screen as it is. Autowrap
    /// stays on, for the programs that reset a terminal with this and expect lines to wrap.
    fn soft_reset(&mut self) {
        // Without autowrap, the next graphic takes the place of the one that filled the row.
        self.pending_wrap &= self.autowrap;
        self.saved_cursor = SavedCursor::default();
        (self.pen, self.charsets) = (Pen::PLAIN, Charsets::START);
        (self.scroll_top, self.scroll_bottom) = (0, self.rows - 1);
        (self.left, self.right, self.side_margins, self.origin) = (0, self.cols - 1, false, false);
        (self.insert, self.autowrap, self.cursor_visible) = (false, true, true);
        (self.application_cursor_keys, self.application_keypad) = (false, false);
    }

    fn string_byte(&mut self, byte: u8) {
        let most = match self.parser {
            _ if self.pane.is_none() => STRING_BYTES,
            Parser::String(b'P') if !self.is_screen() => PICTURE_BYTES,
            _ => PANE_STRING_BYTES,
        };
        if self.string.len() < most { self.string.push(byte); } else { self.string_too_long = true; }
    }

    /// Carry out a control string. An answer to a command of xterm's ends as the command did.
    fn end_string(&mut self, first: u8, end: &str) {
        self.parser = Parser::Text;
        if self.string_too_long { return; }
        let string = core::mem::take(&mut self.string);
        if self.is_screen() { return self.end_screen_string(first, &string, end); }
        if self.pane.is_some() && self.end_pane_string(first, &string, end) { return; }
        match (first, string.as_slice()) {
            (b']', [b'0' | b'2', b';', title @ ..]) => self.title = String::from_utf8_lossy(title).into_owned(),
            (b']', [b'1', which @ (b'0' | b'1'), b';', b'?']) => {
                self.reply_color(&format!("1{}", char::from(*which)), if *which == b'0' { FG_COLOR } else { BG_COLOR }, end);
            }
            // The color of the cursor, and the usual one again.
            (b']', b"12;?") => self.reply_color("12", self.cursor_color.unwrap_or(FG_COLOR), end),
            (b']', [b'1', b'2', b';', color @ ..]) => self.cursor_color = parse_color(color).or(self.cursor_color),
            (b']', b"112") => self.cursor_color = None,
            // One or more of the 256 colors, each with its number, and all or some of the usual ones
            // again. What is on the screen keeps the color that it has, and the pen takes the new one.
            (b']', [b'4', b';', colors @ ..]) => {
                let mut parts = colors.split(|&b| b == b';');
                while let (Some(index), Some(color)) = (parts.next(), parts.next()) {
                    let Some(index) = core::str::from_utf8(index).ok().and_then(|index| index.parse::<u16>().ok()) else { return };
                    match (u8::try_from(index), parse_color(color)) {
                        (Ok(index), _) if color == b"?" => self.reply_color(&format!("4;{index}"), self.shown(Ink::Indexed(index), FG_COLOR), end),
                        (Ok(index), Some(new)) => self.palette()[usize::from(index)] = new,
                        _ => {}
                    }
                }
            }
            (b']', b"104") => self.palette = None,
            (b']', [b'1', b'0', b'4', b';', colors @ ..]) => {
                for index in colors.split(|&b| b == b';') {
                    if let Some(index) = core::str::from_utf8(index).ok().and_then(|index| index.parse::<u8>().ok()) {
                        self.palette()[usize::from(index)] = Self::indexed_color(index);
                    }
                }
            }
            // DECRQSS for DECSCUSR and DECSTBM. Vim asks for the first one, and takes the `P` of a
            // refusal for a command.
            (b'P', b"$q q") => {
                let shape = if self.cursor_shape == 0 { 2 } else { self.cursor_shape };
                let style = 2 * shape - u8::from(self.cursor_blinks);
                self.reply(&format!("\x1bP1$r{style} q\x1b\\"));
            }
            (b'P', b"$qr") => self.reply(&format!("\x1bP1$r{};{}r\x1b\\", self.scroll_top + 1, self.scroll_bottom + 1)),
            // No other setting, and in XTGETTCAP no capability, is known.
            (b'P', [kind @ (b'$' | b'+'), b'q', ..]) => {
                let answer = if *kind == b'$' { "\x1bP0$r\x1b\\" } else { "\x1bP0+r\x1b\\" };
                self.reply(answer);
            }
            _ => {}
        }
    }

    fn reply_color(&mut self, which: &str, Color { r, g, b }: Color, end: &str) {
        self.reply(&format!("\x1b]{which};rgb:{r:02x}{r:02x}/{g:02x}{g:02x}/{b:02x}{b:02x}{end}"));
    }

    fn palette(&mut self) -> &mut [Color; 256] {
        self.palette.get_or_insert_with(|| Box::new(core::array::from_fn(|i| Self::indexed_color(i as u8))))
    }

    /// The color that this is now.
    fn shown(&self, ink: Ink, usual: Color) -> Color {
        match (ink, &self.palette) {
            (Ink::Default, _) => usual,
            (Ink::Fixed(color), _) => color,
            (Ink::Basic(index) | Ink::Indexed(index), Some(palette)) => palette[usize::from(index)],
            (Ink::Basic(index) | Ink::Indexed(index), None) => Self::indexed_color(index),
        }
    }

    /// One of the 256 colors that a terminal starts with.
    fn indexed_color(index: u8) -> Color {
        match index {
            0..=7 => ANSI_COLORS[usize::from(index)],
            8..=15 => { let c = ANSI_COLORS[usize::from(index - 8)]; Color::rgb(c.r.saturating_add(60), c.g.saturating_add(60), c.b.saturating_add(60)) }
            16..=231 => { let n = index - 16; let v = |x: u8| if x == 0 { 0 } else { 55 + 40 * x }; Color::rgb(v(n / 36), v(n / 6 % 6), v(n % 6)) }
            232..=255 => { let v = 8 + 10 * (index - 232); Color::rgb(v, v, v) }
        }
    }
}

#[test]
fn ris_restores_power_on_state() {
    let mut vt = TermEmu::new_wide(12, 4);
    vt.feed(b"history\nmain\n\n\n");
    assert!(!vt.scrollback.lines.is_empty());
    vt.feed(b"\x1b[?1049h\x1b[?1;2004h\x1b[?7;25l\x1b[3g\x1b[2;3r");
    vt.feed(b"\x1b[1;4;7;31;44m\x1b[2;3H\x1bHdirty\x1b7");
    let generation = vt.screen_generation();

    vt.feed(b"\x1bc");
    assert!(vt.cells.iter().all(|cell| cell.ch == ' ' && cell.bg == BG_COLOR));
    assert_eq!(vt.cursor(), (0, 0));
    assert!(vt.scrollback.lines.is_empty());
    assert_ne!(vt.screen_generation(), generation);
    assert!(!vt.alternate_screen() && vt.main_screen.is_none());
    assert!(vt.cursor_visible() && vt.autowrap && !vt.pending_wrap);
    assert!(!vt.application_cursor_keys() && !vt.bracketed_paste());
    assert_eq!((vt.scroll_top, vt.scroll_bottom), (0, 3));

    vt.feed(b"q\x1b8\t");
    let cell = vt.cell(0, 0);
    assert_eq!((cell.ch, cell.fg, cell.bg), ('q', FG_COLOR, BG_COLOR));
    assert!(!cell.bold && !cell.underline && !cell.inverse);
    assert_eq!(vt.cursor(), (8, 0));
    vt.feed("界".as_bytes());
    assert_eq!(vt.cursor(), (10, 0));
}
