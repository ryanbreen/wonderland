#![no_std]

extern crate alloc;
use alloc::{format, string::String, vec, vec::Vec, collections::VecDeque};

mod composed;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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

#[derive(Clone, Copy)]
pub struct Cell {
    pub ch: char,
    /// An undecodable byte, distinct from a valid scalar of the same value.
    pub raw_byte: Option<u8>,
    pub fg: Color,
    pub bg: Color,
    pub bold: bool,
    pub underline: bool,
    pub inverse: bool,
}

impl Cell {
    /// An empty place in the default colors.
    pub const fn blank() -> Self {
        Self { ch: ' ', raw_byte: None, fg: FG_COLOR, bg: BG_COLOR, bold: false, underline: false, inverse: false }
    }

    /// Take a wide character away, the other half of which is lost.
    fn cut_wide(&mut self) {
        if !self.ch.is_ascii() && self.raw_byte.is_none() && bu_locale::wcwidth(self.ch) == 2 { self.ch = ' '; }
    }

    /// Display U+FFFD for undecodable bytes and retain the originals for captures.
    pub fn display_char(&self) -> char {
        if self.raw_byte.is_some() { char::REPLACEMENT_CHARACTER } else { self.ch }
    }
}

/// How the next graphics look (SGR).
#[derive(Clone, Copy)]
struct Pen {
    fg: Color,
    bg: Color,
    bold: bool,
    faint: bool,
    underline: bool,
    inverse: bool,
    hidden: bool,
}

impl Pen {
    const PLAIN: Self =
        Self { fg: FG_COLOR, bg: BG_COLOR, bold: false, faint: false, underline: false, inverse: false, hidden: false };

    /// A space in this look. A cell has no faint or hidden text, only the colors that make it so.
    fn space(&self) -> Cell {
        let half = |a: u8, b: u8| ((u16::from(a) * 5 + u16::from(b) * 3) / 8) as u8;
        let fg = match self {
            Self { hidden: true, .. } => self.bg,
            Self { faint: true, fg, bg, .. } => Color::rgb(half(fg.r, bg.r), half(fg.g, bg.g), half(fg.b, bg.b)),
            _ => self.fg,
        };
        // A terminal can draw bold text in a brighter color, which would show what is hidden.
        let bold = self.bold && !self.hidden;
        Cell { ch: ' ', raw_byte: None, fg, bg: self.bg, bold, underline: self.underline, inverse: self.inverse }
    }

    /// What an erased place shows: the background, and nothing else of the look.
    fn erased(&self) -> Cell { Cell { bg: self.bg, ..Cell::blank() } }
}

/// Which of the sets G0 and G1 have DEC's special graphics, and whether G1 is in use.
///
/// G1 has them from the start: the entry `bterm` of terminfo turns to them with SO alone.
#[derive(Clone, Copy)]
struct Charsets {
    graphics: [bool; 2],
    shifted: bool,
}

impl Charsets {
    const START: Self = Self { graphics: [false, true], shifted: false };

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
    y: usize,
    pen: Pen,
    charsets: Charsets,
    autowrap: bool,
    pending_wrap: bool,
}

impl Default for SavedCursor {
    fn default() -> Self {
        Self { x: 0, y: 0, pen: Pen::PLAIN, charsets: Charsets::START, autowrap: true, pending_wrap: false }
    }
}

struct MainScreen {
    cells: Vec<Cell>,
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
    cells: Vec<Cell>,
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
    application_cursor_keys: bool,
    bracketed_paste: bool,
    wide_cells: bool,
    parser: Parser,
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
    /// Answers to the program's questions, for the owner to send.
    pub replies: VecDeque<u8>,
}

/// DA: a VT100 with the advanced video option.
const ATTRIBUTES: &str = "\x1b[?1;2c";

/// Every eighth column has a tab stop at the start, but not the first (VT100 User Guide).
fn usual_tab_stop(column: usize) -> bool { column != 0 && column % 8 == 0 }

/// A screen in another size, with the text that fits, from the top left.
fn resized(cells: &[Cell], cols: usize, new_cols: usize, new_rows: usize, wide_cells: bool) -> Vec<Cell> {
    let mut result = vec![Cell::blank(); new_cols * new_rows];
    let width = cols.min(new_cols);
    for (new, old) in result.chunks_exact_mut(new_cols).zip(cells.chunks_exact(cols)) {
        new[..width].copy_from_slice(&old[..width]);
        if wide_cells && new_cols < cols { new[width - 1].cut_wide(); }
    }
    result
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
            cells: vec![Cell::blank(); cols * rows],
            cursor_x: start.x,
            cursor_y: start.y,
            pending_wrap: start.pending_wrap,
            pen: start.pen,
            charsets: start.charsets,
            last_graphic: ' ',
            scroll_top: 0,
            scroll_bottom: rows - 1,
            tab_stops: (0..cols).map(usual_tab_stop).collect(),
            saved_cursor: start,
            main_screen: None,
            alternate: false,
            autowrap: start.autowrap,
            insert: false,
            newline: false,
            cursor_visible: true,
            application_cursor_keys: false,
            bracketed_paste: false,
            wide_cells: false,
            parser: Parser::Text,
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
            replies: VecDeque::new(),
        }
    }

    /// Use Unicode display widths on graphical terminals. Fixed-cell
    /// consoles keep one cell per graphic with the ordinary constructor.
    pub fn new_wide(cols: usize, rows: usize) -> Self {
        Self { wide_cells: true, ..Self::new(cols, rows) }
    }

    /// Change the size. Both screens keep the text that fits, from the top left. What DECSC
    /// saved stays as it is, and DECRC fits it to the size of that time.
    pub fn resize(&mut self, new_cols: usize, new_rows: usize) {
        let (cols, rows) = (new_cols.max(1), new_rows.max(1));
        if (cols, rows) == (self.cols, self.rows) { return; }
        self.cells = resized(&self.cells, self.cols, cols, rows, self.wide_cells);
        if let Some(main) = &mut self.main_screen {
            main.cells = resized(&main.cells, self.cols, cols, rows, self.wide_cells);
            (main.scroll_top, main.scroll_bottom) = (0, rows - 1);
            main.cursor.x = main.cursor.x.min(cols - 1);
            main.cursor.y = main.cursor.y.min(rows - 1);
            main.cursor.pending_wrap = false;
        }
        (self.cols, self.rows) = (cols, rows);
        (self.scroll_top, self.scroll_bottom) = (0, rows - 1);
        self.tab_stops.extend((self.tab_stops.len()..cols).map(usual_tab_stop));
        self.move_to(self.cursor_x, self.cursor_y);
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
        let ch = self.view_cell(x, y).display_char();
        if self.wide_cells && ch == ' ' && x > 0 && bu_locale::wcwidth(self.view_cell(x - 1, y).ch) == 2 {
            None
        } else {
            Some(ch)
        }
    }

    pub fn cursor(&self) -> (usize, usize) { (self.cursor_x, self.cursor_y) }
    pub fn alternate_screen(&self) -> bool { self.alternate }
    pub fn title(&self) -> &str { &self.title }
    pub fn application_cursor_keys(&self) -> bool { self.application_cursor_keys }
    pub fn cursor_visible(&self) -> bool { self.cursor_visible }
    pub fn size(&self) -> (usize, usize) { (self.cols, self.rows) }
    pub fn feed(&mut self, bytes: &[u8]) {
        if !bytes.is_empty() { self.view_offset = 0; }
        let mut rest = bytes;
        while let Some((&byte, after)) = rest.split_first() {
            let graphics = match self.parser {
                Parser::Text if self.utf8_len == 0 => rest.iter().take_while(|b| matches!(b, b' '..=b'~')).count(),
                _ => 0,
            };
            if graphics == 0 {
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

    /// Select a character set (ECMA-35). Other sequences with an intermediate byte do nothing.
    fn designate(&mut self, first: u8, set: u8) {
        self.parser = Parser::Text;
        match first {
            b'(' => self.charsets.graphics[0] = set == b'0',
            b')' => self.charsets.graphics[1] = set == b'0',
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
                if self.newline { self.cursor_x = 0; }
            }
            CR => self.move_to(0, self.cursor_y),
            BS => self.move_to(self.cursor_x.saturating_sub(1), self.cursor_y),
            HT => {
                let stop = (self.cursor_x + 1..self.cols).find(|&x| self.tab_stops[x]);
                self.move_to(stop.unwrap_or(self.cols - 1), self.cursor_y);
            }
            SO | SI => self.charsets.shifted = byte == SO,
            ESC => self.parser = Parser::Escape,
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
                self.cursor_x = 0;
            }
            b'M' => self.index(true),
            b'H' => self.tab_stops[self.cursor_x] = true,
            b'7' => self.saved_cursor = self.cursor_state(),
            b'8' => self.restore_cursor(self.saved_cursor),
            b'Z' => self.reply(ATTRIBUTES),
            b'c' => self.reset(),
            _ => {}
        }
    }

    /// Carry out a control sequence. The names are ECMA-48's, DEC's, and xterm's.
    fn control(&mut self, last: u8, sequence: &ControlSequence) {
        let first = sequence.parameters[0];
        match (sequence.private, sequence.intermediate, last) {
            (0, 0, b'm') => return self.select_rendition(sequence),
            // Only SGR has parameters in parts.
            _ if sequence.parts != 0 => return,
            (0, 0, _) => {}
            (b'?', 0, b'h' | b'l') => {
                for &mode in sequence.parameters() { self.private_mode(mode, last == b'h'); }
                return;
            }
            // Secondary DA: a VT100 without a version. XTVERSION. DECSTR. DECRQM.
            // The answer has the form of the question with more parameters. A program that sends
            // it back, as an echo does, gets no other one.
            (b'>', 0, b'c') if sequence.parameters() == [0] => return self.reply("\x1b[>0;0;0c"),
            (b'>', 0, b'q') if first == 0 => return self.reply("\x1bP>|libvt\x1b\\"),
            (0, b'!', b'p') => return self.soft_reset(),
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
            b'H' | b'f' => self.move_to(sequence.count(1) - 1, n - 1),
            b'A' => self.move_to(x, self.row_above(n)),
            b'B' | b'e' => self.move_to(x, self.row_below(n)),
            b'C' | b'a' => self.move_to(x + n, y),
            b'D' => self.move_to(x.saturating_sub(n), y),
            b'E' => self.move_to(0, self.row_below(n)),
            b'F' => self.move_to(0, self.row_above(n)),
            b'G' | b'`' => self.move_to(n - 1, y),
            b'd' => self.move_to(x, n - 1),
            // CHT and CBT.
            b'I' => {
                for _ in 0..n.min(self.cols) { self.text_byte(HT); }
            }
            b'Z' => {
                let stop = (1..x).rev().filter(|&x| self.tab_stops[x]).nth(n - 1);
                self.move_to(stop.unwrap_or(0), y);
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
                self.cells[erased].fill(self.pen.erased());
            }
            // IL and DL.
            b'L' | b'M' => {
                self.pending_wrap = false;
                if (self.scroll_top..=self.scroll_bottom).contains(&y) {
                    self.scroll_region(y, self.scroll_bottom, n, last == b'L');
                    self.cursor_x = 0;
                }
            }
            // SU and SD. With more parameters SD is another function of xterm.
            b'S' => self.scroll_up(n),
            b'T' if sequence.last == 0 => self.scroll_region(self.scroll_top, self.scroll_bottom, n, true),
            // ICH, DCH, and ECH.
            b'@' | b'P' | b'X' => {
                self.pending_wrap = false;
                self.edit_characters(last, n);
            }
            // DECSTBM.
            b'r' => {
                let bottom = match sequence.parameters[1] { 0 => self.rows, row => usize::from(row) };
                if n < bottom && bottom <= self.rows {
                    (self.scroll_top, self.scroll_bottom) = (n - 1, bottom - 1);
                    self.move_to(0, 0);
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
                6 => self.reply(&format!("\x1b[{};{}R", y + 1, x + 1)),
                _ => {}
            },
            // DA.
            b'c' if first == 0 => self.reply(ATTRIBUTES),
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

    fn reply(&mut self, text: &str) { self.replies.extend(text.bytes()); }

    /// Put the cursor in a place, or as near to it as the screen reaches.
    fn move_to(&mut self, x: usize, y: usize) {
        self.cursor_x = x.min(self.cols - 1);
        self.cursor_y = y.min(self.rows - 1);
        self.pending_wrap = false;
    }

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
            7 => Some(self.autowrap),
            25 => Some(self.cursor_visible),
            47 | 1047 | 1049 => Some(self.alternate),
            2004 => Some(self.bracketed_paste),
            _ => None,
        }
    }

    fn private_mode(&mut self, mode: u16, on: bool) {
        match mode {
            1 => self.application_cursor_keys = on,
            7 => {
                self.autowrap = on;
                self.pending_wrap = false;
            }
            25 => self.cursor_visible = on,
            // Only 1049 saves the cursor, and puts it back.
            47 | 1047 => {
                let here = self.cursor_state();
                self.alternate_screen_mode(on);
                self.restore_cursor(here);
            }
            1048 if on => self.saved_cursor = self.cursor_state(),
            1048 => self.restore_cursor(self.saved_cursor),
            1049 => self.alternate_screen_mode(on),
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
            3 => return self.scrollback.lines.clear(),
            _ => return,
        };
        if erased.len() == self.cells.len() { self.screen_generation = self.screen_generation.wrapping_add(1); }
        self.cut_wide(erased.start);
        self.cells[erased].fill(self.pen.erased());
    }

    /// SGR.
    fn select_rendition(&mut self, sequence: &ControlSequence) {
        let parameters = sequence.parameters();
        let mut at = 0;
        while at < parameters.len() {
            let code = parameters[at];
            let parts = sequence.parts(at);
            let after = &parameters[at + 1..];
            at += parts;
            match code {
                0 => self.pen = Pen::PLAIN,
                1 => self.pen.bold = true,
                2 => self.pen.faint = true,
                22 => (self.pen.bold, self.pen.faint) = (false, false),
                // `4:0` is none, and the other kinds of lines are drawn as this one.
                4 => self.pen.underline = parts == 1 || after[0] != 0,
                21 => self.pen.underline = true,
                24 => self.pen.underline = false,
                7 | 27 => self.pen.inverse = code == 7,
                8 | 28 => self.pen.hidden = code == 8,
                39 => self.pen.fg = FG_COLOR,
                49 => self.pen.bg = BG_COLOR,
                38 | 48 | 58 => {
                    // In parts (ISO 8613-6), a color can have the number of its space before it.
                    let color = match (parts, after) {
                        (1, &[5, index, ..]) => {
                            at += 2;
                            Self::indexed_color(index)
                        }
                        (1, &[2, r, g, b, ..]) => {
                            at += 4;
                            Self::direct_color(r, g, b)
                        }
                        // The rest is the beginning of a color, or one of a kind that is
                        // not known, so nobody can say where it ends.
                        (1, _) => return,
                        (3, &[5, index, ..]) => Self::indexed_color(index),
                        (5, &[2, r, g, b, ..]) | (6.., &[2, _, r, g, b, ..]) => Self::direct_color(r, g, b),
                        _ => None,
                    };
                    match (code, color) {
                        (38, Some(color)) => self.pen.fg = color,
                        (48, Some(color)) => self.pen.bg = color,
                        // 58 is the color of the underline, which has the text's here.
                        _ => {}
                    }
                }
                30..=37 => self.pen.fg = Self::indexed_color(code - 30).unwrap_or(self.pen.fg),
                40..=47 => self.pen.bg = Self::indexed_color(code - 40).unwrap_or(self.pen.bg),
                90..=97 => self.pen.fg = Self::indexed_color(code - 90 + 8).unwrap_or(self.pen.fg),
                100..=107 => self.pen.bg = Self::indexed_color(code - 100 + 8).unwrap_or(self.pen.bg),
                _ => {}
            }
        }
    }

    fn direct_color(r: u16, g: u16, b: u16) -> Option<Color> {
        Some(Color::rgb(u8::try_from(r).ok()?, u8::try_from(g).ok()?, u8::try_from(b).ok()?))
    }

    /// Go to the next row if the last graphic filled its own.
    fn wrap(&mut self) {
        if core::mem::take(&mut self.pending_wrap) && self.autowrap {
            self.index(false);
            self.cursor_x = 0;
        }
    }

    /// Go on after graphics that end before this column.
    fn advance_to(&mut self, x: usize) {
        self.cursor_x = x.min(self.cols - 1);
        self.pending_wrap = x >= self.cols;
    }

    /// If a wide character's second half is at this index, take the character away: what
    /// changes the half would leave the other one.
    fn cut_wide(&mut self, at: usize) {
        if at % self.cols != 0 && self.wide_cells { self.cells[at - 1].cut_wide(); }
    }

    /// Put graphics of ASCII on the screen, as many at once as the row takes.
    fn put_ascii(&mut self, text: &[u8]) {
        let style = self.pen.space();
        let draws = self.charsets.draws();
        let graphic = |byte: u8| match byte {
            b'_'..=b'~' if draws => SPECIAL_GRAPHICS[usize::from(byte - b'_')],
            _ => char::from(byte),
        };
        let mut rest = text;
        while !rest.is_empty() {
            self.wrap();
            let (now, later) = rest.split_at(rest.len().min(self.cols - self.cursor_x));
            if self.insert { self.edit_characters(b'@', now.len()); }
            let start = self.cursor_y * self.cols + self.cursor_x;
            self.cut_wide(start);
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
        match bu_locale::wcwidth(ch) {
            0 => self.add_mark(ch),
            // The controls of ISO 6429's second set, which UTF-8 text has no use for.
            _ if matches!(ch, '\u{80}'..='\u{9f}') => {}
            _ => self.put_graphic(ch, None),
        }
    }

    /// Turn the letter before the cursor into the one that it is with this mark. A cell has one
    /// character, so a mark that no letter of Unicode has is lost.
    fn add_mark(&mut self, mark: char) {
        let row = self.cursor_y * self.cols;
        let Some(mut at) = (self.cursor_x + usize::from(self.pending_wrap)).checked_sub(1) else { return };
        if at > 0 && self.wide_cells && bu_locale::wcwidth(self.cells[row + at - 1].ch) == 2 { at -= 1; }
        let cell = &mut self.cells[row + at];
        if let Some(letter) = compose(cell.ch, mark).filter(|_| cell.raw_byte.is_none()) {
            cell.ch = letter;
            self.last_graphic = letter;
        }
    }

    /// Fill the next cell, or the next two with a wide character. An undecodable byte comes as `raw_byte`.
    fn put_graphic(&mut self, ch: char, raw_byte: Option<u8>) {
        let wide = self.wide_cells && raw_byte.is_none() && self.cols > 1 && bu_locale::wcwidth(ch) == 2;
        self.wrap();
        if wide && self.cursor_x == self.cols - 1 {
            // Both halves have to be in one row: in the next one, or without autowrap at the end of this one.
            if self.autowrap {
                self.pending_wrap = true;
                self.wrap();
            } else {
                self.cursor_x -= 1;
            }
        }
        if self.insert { self.edit_characters(b'@', 1 + usize::from(wide)); }
        let style = self.pen.space();
        let at = self.cursor_y * self.cols + self.cursor_x;
        self.cut_wide(at);
        self.cells[at] = Cell { ch, raw_byte, ..style };
        if wide { self.cells[at + 1] = style; }
        self.advance_to(self.cursor_x + 1 + usize::from(wide));
        if raw_byte.is_none() { self.last_graphic = ch; }
    }

    fn cursor_state(&self) -> SavedCursor {
        SavedCursor { x: self.cursor_x, y: self.cursor_y, pen: self.pen, charsets: self.charsets,
            autowrap: self.autowrap, pending_wrap: self.pending_wrap }
    }

    fn restore_cursor(&mut self, saved: SavedCursor) {
        self.cursor_x = saved.x.min(self.cols - 1);
        self.cursor_y = saved.y.min(self.rows - 1);
        self.pen = saved.pen;
        self.charsets = saved.charsets;
        self.autowrap = saved.autowrap;
        self.pending_wrap = saved.pending_wrap && self.cursor_x == self.cols - 1;
    }

    fn alternate_screen_mode(&mut self, enabled: bool) {
        if enabled == self.alternate { return; }
        self.screen_generation = self.screen_generation.wrapping_add(1);
        if enabled {
            let cursor = self.cursor_state();
            self.main_screen = Some(MainScreen {
                cells: core::mem::replace(&mut self.cells, vec![Cell::blank(); self.cols * self.rows]),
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

    fn scroll_region(&mut self, top: usize, bottom: usize, count: usize, down: bool) {
        let n = count.min(bottom - top + 1);
        if n != 0 { self.scroll_generation = self.scroll_generation.wrapping_add(1); }
        let start = top * self.cols;
        let end = (bottom + 1) * self.cols;
        let shift = n * self.cols;
        let blank = self.pen.erased();
        if down {
            self.cells.copy_within(start..end - shift, start + shift);
            self.cells[start..start + shift].fill(blank);
        } else {
            self.cells.copy_within(start + shift..end, start);
            self.cells[end - shift..end].fill(blank);
        }
    }

    fn index(&mut self, reverse: bool) {
        self.pending_wrap = false;
        if reverse {
            if self.cursor_y == self.scroll_top {
                self.scroll_region(self.scroll_top, self.scroll_bottom, 1, true);
            } else { self.cursor_y = self.cursor_y.saturating_sub(1); }
        } else if self.cursor_y == self.scroll_bottom {
            self.scroll_up(1);
        } else { self.cursor_y = (self.cursor_y + 1).min(self.rows - 1); }
    }

    /// Scroll toward the top. What leaves the main screen there goes to the history.
    fn scroll_up(&mut self, count: usize) {
        if !self.alternate && self.scroll_top == 0 && self.scroll_bottom == self.rows - 1 {
            for row in self.cells.chunks_exact(self.cols).take(count) {
                if self.scrollback.lines.len() == 1000 { self.scrollback.lines.pop_front(); }
                self.scrollback.lines.push_back(row.to_vec());
            }
        }
        self.scroll_region(self.scroll_top, self.scroll_bottom, count, false);
    }

    fn edit_characters(&mut self, cmd: u8, count: usize) {
        let start = self.cursor_y * self.cols + self.cursor_x;
        self.cut_wide(start);
        let end = (self.cursor_y + 1) * self.cols;
        let n = count.min(self.cols - self.cursor_x);
        let blank = self.pen.erased();
        match cmd {
            b'@' => {
                self.cells.copy_within(start..end - n, start + n);
                self.cells[start..start + n].fill(blank);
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
        *self = Self {
            replies: core::mem::take(&mut self.replies),
            wide_cells: self.wide_cells,
            screen_generation: self.screen_generation.wrapping_add(1),
            scroll_generation: self.scroll_generation,
            ..Self::new(self.cols, self.rows)
        };
    }

    /// DECSTR (VT510 Video Terminal Programmer Information, table 5-9), which leaves the screen as it is. Autowrap
    /// stays on, for the programs that reset a terminal with this and expect lines to wrap.
    fn soft_reset(&mut self) {
        self.saved_cursor = SavedCursor::default();
        (self.pen, self.charsets) = (Pen::PLAIN, Charsets::START);
        (self.scroll_top, self.scroll_bottom) = (0, self.rows - 1);
        (self.insert, self.autowrap, self.cursor_visible) = (false, true, true);
        self.application_cursor_keys = false;
    }

    fn string_byte(&mut self, byte: u8) {
        if self.string.len() < STRING_BYTES { self.string.push(byte); } else { self.string_too_long = true; }
    }

    /// Carry out a control string. An answer to a command of xterm's ends as the command did.
    fn end_string(&mut self, first: u8, end: &str) {
        self.parser = Parser::Text;
        if self.string_too_long { return; }
        match (first, self.string.as_slice()) {
            (b']', [b'0' | b'2', b';', title @ ..]) => self.title = String::from_utf8_lossy(title).into_owned(),
            (b']', [b'1', which @ (b'0' | b'1'), b';', b'?']) => {
                let (Color { r, g, b }, which) = (if *which == b'0' { FG_COLOR } else { BG_COLOR }, char::from(*which));
                self.reply(&format!("\x1b]1{which};rgb:{r:02x}{r:02x}/{g:02x}{g:02x}/{b:02x}{b:02x}{end}"));
            }
            // DECRQSS and XTGETTCAP: no setting and no capability is known.
            (b'P', [kind @ (b'$' | b'+'), b'q', ..]) => {
                let answer = if *kind == b'$' { "\x1bP0$r\x1b\\" } else { "\x1bP0+r\x1b\\" };
                self.reply(answer);
            }
            _ => {}
        }
    }

    fn indexed_color(index: u16) -> Option<Color> {
        match index {
            0..=7 => Some(ANSI_COLORS[index as usize]),
            8..=15 => { let c = ANSI_COLORS[(index - 8) as usize]; Some(Color::rgb(c.r.saturating_add(60), c.g.saturating_add(60), c.b.saturating_add(60))) }
            16..=231 => { let n = index - 16; let v = |x: u16| if x == 0 { 0 } else { (55 + 40 * x) as u8 }; Some(Color::rgb(v(n / 36), v(n / 6 % 6), v(n % 6))) }
            232..=255 => { let v = (8 + 10 * (index - 232)) as u8; Some(Color::rgb(v, v, v)) }
            _ => None,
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
