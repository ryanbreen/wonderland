#![no_std]

extern crate alloc;
use alloc::{format, string::String, vec, vec::Vec, collections::VecDeque};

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

// Unicode Mn and Me ranges from userland/data/unicode/UnicodeData.txt.
const COMBINING: &[(u32, u32)] = &[
    (0x300, 0x36f),
    (0x483, 0x489),
    (0x591, 0x5bd),
    (0x5bf, 0x5bf),
    (0x5c1, 0x5c2),
    (0x5c4, 0x5c5),
    (0x5c7, 0x5c7),
    (0x610, 0x61a),
    (0x64b, 0x65f),
    (0x670, 0x670),
    (0x6d6, 0x6dc),
    (0x6df, 0x6e4),
    (0x6e7, 0x6e8),
    (0x6ea, 0x6ed),
    (0x711, 0x711),
    (0x730, 0x74a),
    (0x7a6, 0x7b0),
    (0x7eb, 0x7f3),
    (0x7fd, 0x7fd),
    (0x816, 0x819),
    (0x81b, 0x823),
    (0x825, 0x827),
    (0x829, 0x82d),
    (0x859, 0x85b),
    (0x897, 0x89f),
    (0x8ca, 0x8e1),
    (0x8e3, 0x902),
    (0x93a, 0x93a),
    (0x93c, 0x93c),
    (0x941, 0x948),
    (0x94d, 0x94d),
    (0x951, 0x957),
    (0x962, 0x963),
    (0x981, 0x981),
    (0x9bc, 0x9bc),
    (0x9c1, 0x9c4),
    (0x9cd, 0x9cd),
    (0x9e2, 0x9e3),
    (0x9fe, 0x9fe),
    (0xa01, 0xa02),
    (0xa3c, 0xa3c),
    (0xa41, 0xa42),
    (0xa47, 0xa48),
    (0xa4b, 0xa4d),
    (0xa51, 0xa51),
    (0xa70, 0xa71),
    (0xa75, 0xa75),
    (0xa81, 0xa82),
    (0xabc, 0xabc),
    (0xac1, 0xac5),
    (0xac7, 0xac8),
    (0xacd, 0xacd),
    (0xae2, 0xae3),
    (0xafa, 0xaff),
    (0xb01, 0xb01),
    (0xb3c, 0xb3c),
    (0xb3f, 0xb3f),
    (0xb41, 0xb44),
    (0xb4d, 0xb4d),
    (0xb55, 0xb56),
    (0xb62, 0xb63),
    (0xb82, 0xb82),
    (0xbc0, 0xbc0),
    (0xbcd, 0xbcd),
    (0xc00, 0xc00),
    (0xc04, 0xc04),
    (0xc3c, 0xc3c),
    (0xc3e, 0xc40),
    (0xc46, 0xc48),
    (0xc4a, 0xc4d),
    (0xc55, 0xc56),
    (0xc62, 0xc63),
    (0xc81, 0xc81),
    (0xcbc, 0xcbc),
    (0xcbf, 0xcbf),
    (0xcc6, 0xcc6),
    (0xccc, 0xccd),
    (0xce2, 0xce3),
    (0xd00, 0xd01),
    (0xd3b, 0xd3c),
    (0xd41, 0xd44),
    (0xd4d, 0xd4d),
    (0xd62, 0xd63),
    (0xd81, 0xd81),
    (0xdca, 0xdca),
    (0xdd2, 0xdd4),
    (0xdd6, 0xdd6),
    (0xe31, 0xe31),
    (0xe34, 0xe3a),
    (0xe47, 0xe4e),
    (0xeb1, 0xeb1),
    (0xeb4, 0xebc),
    (0xec8, 0xece),
    (0xf18, 0xf19),
    (0xf35, 0xf35),
    (0xf37, 0xf37),
    (0xf39, 0xf39),
    (0xf71, 0xf7e),
    (0xf80, 0xf84),
    (0xf86, 0xf87),
    (0xf8d, 0xf97),
    (0xf99, 0xfbc),
    (0xfc6, 0xfc6),
    (0x102d, 0x1030),
    (0x1032, 0x1037),
    (0x1039, 0x103a),
    (0x103d, 0x103e),
    (0x1058, 0x1059),
    (0x105e, 0x1060),
    (0x1071, 0x1074),
    (0x1082, 0x1082),
    (0x1085, 0x1086),
    (0x108d, 0x108d),
    (0x109d, 0x109d),
    (0x135d, 0x135f),
    (0x1712, 0x1714),
    (0x1732, 0x1733),
    (0x1752, 0x1753),
    (0x1772, 0x1773),
    (0x17b4, 0x17b5),
    (0x17b7, 0x17bd),
    (0x17c6, 0x17c6),
    (0x17c9, 0x17d3),
    (0x17dd, 0x17dd),
    (0x180b, 0x180d),
    (0x180f, 0x180f),
    (0x1885, 0x1886),
    (0x18a9, 0x18a9),
    (0x1920, 0x1922),
    (0x1927, 0x1928),
    (0x1932, 0x1932),
    (0x1939, 0x193b),
    (0x1a17, 0x1a18),
    (0x1a1b, 0x1a1b),
    (0x1a56, 0x1a56),
    (0x1a58, 0x1a5e),
    (0x1a60, 0x1a60),
    (0x1a62, 0x1a62),
    (0x1a65, 0x1a6c),
    (0x1a73, 0x1a7c),
    (0x1a7f, 0x1a7f),
    (0x1ab0, 0x1add),
    (0x1ae0, 0x1aeb),
    (0x1b00, 0x1b03),
    (0x1b34, 0x1b34),
    (0x1b36, 0x1b3a),
    (0x1b3c, 0x1b3c),
    (0x1b42, 0x1b42),
    (0x1b6b, 0x1b73),
    (0x1b80, 0x1b81),
    (0x1ba2, 0x1ba5),
    (0x1ba8, 0x1ba9),
    (0x1bab, 0x1bad),
    (0x1be6, 0x1be6),
    (0x1be8, 0x1be9),
    (0x1bed, 0x1bed),
    (0x1bef, 0x1bf1),
    (0x1c2c, 0x1c33),
    (0x1c36, 0x1c37),
    (0x1cd0, 0x1cd2),
    (0x1cd4, 0x1ce0),
    (0x1ce2, 0x1ce8),
    (0x1ced, 0x1ced),
    (0x1cf4, 0x1cf4),
    (0x1cf8, 0x1cf9),
    (0x1dc0, 0x1dff),
    (0x20d0, 0x20f0),
    (0x2cef, 0x2cf1),
    (0x2d7f, 0x2d7f),
    (0x2de0, 0x2dff),
    (0x302a, 0x302d),
    (0x3099, 0x309a),
    (0xa66f, 0xa672),
    (0xa674, 0xa67d),
    (0xa69e, 0xa69f),
    (0xa6f0, 0xa6f1),
    (0xa802, 0xa802),
    (0xa806, 0xa806),
    (0xa80b, 0xa80b),
    (0xa825, 0xa826),
    (0xa82c, 0xa82c),
    (0xa8c4, 0xa8c5),
    (0xa8e0, 0xa8f1),
    (0xa8ff, 0xa8ff),
    (0xa926, 0xa92d),
    (0xa947, 0xa951),
    (0xa980, 0xa982),
    (0xa9b3, 0xa9b3),
    (0xa9b6, 0xa9b9),
    (0xa9bc, 0xa9bd),
    (0xa9e5, 0xa9e5),
    (0xaa29, 0xaa2e),
    (0xaa31, 0xaa32),
    (0xaa35, 0xaa36),
    (0xaa43, 0xaa43),
    (0xaa4c, 0xaa4c),
    (0xaa7c, 0xaa7c),
    (0xaab0, 0xaab0),
    (0xaab2, 0xaab4),
    (0xaab7, 0xaab8),
    (0xaabe, 0xaabf),
    (0xaac1, 0xaac1),
    (0xaaec, 0xaaed),
    (0xaaf6, 0xaaf6),
    (0xabe5, 0xabe5),
    (0xabe8, 0xabe8),
    (0xabed, 0xabed),
    (0xfb1e, 0xfb1e),
    (0xfe00, 0xfe0f),
    (0xfe20, 0xfe2f),
    (0x101fd, 0x101fd),
    (0x102e0, 0x102e0),
    (0x10376, 0x1037a),
    (0x10a01, 0x10a03),
    (0x10a05, 0x10a06),
    (0x10a0c, 0x10a0f),
    (0x10a38, 0x10a3a),
    (0x10a3f, 0x10a3f),
    (0x10ae5, 0x10ae6),
    (0x10d24, 0x10d27),
    (0x10d69, 0x10d6d),
    (0x10eab, 0x10eac),
    (0x10efa, 0x10eff),
    (0x10f46, 0x10f50),
    (0x10f82, 0x10f85),
    (0x11001, 0x11001),
    (0x11038, 0x11046),
    (0x11070, 0x11070),
    (0x11073, 0x11074),
    (0x1107f, 0x11081),
    (0x110b3, 0x110b6),
    (0x110b9, 0x110ba),
    (0x110c2, 0x110c2),
    (0x11100, 0x11102),
    (0x11127, 0x1112b),
    (0x1112d, 0x11134),
    (0x11173, 0x11173),
    (0x11180, 0x11181),
    (0x111b6, 0x111be),
    (0x111c9, 0x111cc),
    (0x111cf, 0x111cf),
    (0x1122f, 0x11231),
    (0x11234, 0x11234),
    (0x11236, 0x11237),
    (0x1123e, 0x1123e),
    (0x11241, 0x11241),
    (0x112df, 0x112df),
    (0x112e3, 0x112ea),
    (0x11300, 0x11301),
    (0x1133b, 0x1133c),
    (0x11340, 0x11340),
    (0x11366, 0x1136c),
    (0x11370, 0x11374),
    (0x113bb, 0x113c0),
    (0x113ce, 0x113ce),
    (0x113d0, 0x113d0),
    (0x113d2, 0x113d2),
    (0x113e1, 0x113e2),
    (0x11438, 0x1143f),
    (0x11442, 0x11444),
    (0x11446, 0x11446),
    (0x1145e, 0x1145e),
    (0x114b3, 0x114b8),
    (0x114ba, 0x114ba),
    (0x114bf, 0x114c0),
    (0x114c2, 0x114c3),
    (0x115b2, 0x115b5),
    (0x115bc, 0x115bd),
    (0x115bf, 0x115c0),
    (0x115dc, 0x115dd),
    (0x11633, 0x1163a),
    (0x1163d, 0x1163d),
    (0x1163f, 0x11640),
    (0x116ab, 0x116ab),
    (0x116ad, 0x116ad),
    (0x116b0, 0x116b5),
    (0x116b7, 0x116b7),
    (0x1171d, 0x1171d),
    (0x1171f, 0x1171f),
    (0x11722, 0x11725),
    (0x11727, 0x1172b),
    (0x1182f, 0x11837),
    (0x11839, 0x1183a),
    (0x1193b, 0x1193c),
    (0x1193e, 0x1193e),
    (0x11943, 0x11943),
    (0x119d4, 0x119d7),
    (0x119da, 0x119db),
    (0x119e0, 0x119e0),
    (0x11a01, 0x11a0a),
    (0x11a33, 0x11a38),
    (0x11a3b, 0x11a3e),
    (0x11a47, 0x11a47),
    (0x11a51, 0x11a56),
    (0x11a59, 0x11a5b),
    (0x11a8a, 0x11a96),
    (0x11a98, 0x11a99),
    (0x11b60, 0x11b60),
    (0x11b62, 0x11b64),
    (0x11b66, 0x11b66),
    (0x11c30, 0x11c36),
    (0x11c38, 0x11c3d),
    (0x11c3f, 0x11c3f),
    (0x11c92, 0x11ca7),
    (0x11caa, 0x11cb0),
    (0x11cb2, 0x11cb3),
    (0x11cb5, 0x11cb6),
    (0x11d31, 0x11d36),
    (0x11d3a, 0x11d3a),
    (0x11d3c, 0x11d3d),
    (0x11d3f, 0x11d45),
    (0x11d47, 0x11d47),
    (0x11d90, 0x11d91),
    (0x11d95, 0x11d95),
    (0x11d97, 0x11d97),
    (0x11ef3, 0x11ef4),
    (0x11f00, 0x11f01),
    (0x11f36, 0x11f3a),
    (0x11f40, 0x11f40),
    (0x11f42, 0x11f42),
    (0x11f5a, 0x11f5a),
    (0x13440, 0x13440),
    (0x13447, 0x13455),
    (0x1611e, 0x16129),
    (0x1612d, 0x1612f),
    (0x16af0, 0x16af4),
    (0x16b30, 0x16b36),
    (0x16f4f, 0x16f4f),
    (0x16f8f, 0x16f92),
    (0x16fe4, 0x16fe4),
    (0x1bc9d, 0x1bc9e),
    (0x1cf00, 0x1cf2d),
    (0x1cf30, 0x1cf46),
    (0x1d167, 0x1d169),
    (0x1d17b, 0x1d182),
    (0x1d185, 0x1d18b),
    (0x1d1aa, 0x1d1ad),
    (0x1d242, 0x1d244),
    (0x1da00, 0x1da36),
    (0x1da3b, 0x1da6c),
    (0x1da75, 0x1da75),
    (0x1da84, 0x1da84),
    (0x1da9b, 0x1da9f),
    (0x1daa1, 0x1daaf),
    (0x1e000, 0x1e006),
    (0x1e008, 0x1e018),
    (0x1e01b, 0x1e021),
    (0x1e023, 0x1e024),
    (0x1e026, 0x1e02a),
    (0x1e08f, 0x1e08f),
    (0x1e130, 0x1e136),
    (0x1e2ae, 0x1e2ae),
    (0x1e2ec, 0x1e2ef),
    (0x1e4ec, 0x1e4ef),
    (0x1e5ee, 0x1e5ef),
    (0x1e6e3, 0x1e6e3),
    (0x1e6e6, 0x1e6e6),
    (0x1e6ee, 0x1e6ef),
    (0x1e6f5, 0x1e6f5),
    (0x1e8d0, 0x1e8d6),
    (0x1e944, 0x1e94a),
    (0xe0100, 0xe01ef)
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

    /// Display U+FFFD for undecodable bytes and retain the originals for captures.
    pub fn display_char(&self) -> char {
        if self.raw_byte.is_some() { char::REPLACEMENT_CHARACTER } else { self.ch }
    }
}

#[derive(Clone, Copy)]
struct SavedCursor {
    x: usize,
    y: usize,
    fg: Color,
    bg: Color,
    bold: bool,
    underline: bool,
    inverse: bool,
    autowrap: bool,
    pending_wrap: bool,
}

impl Default for SavedCursor {
    fn default() -> Self {
        Self { x: 0, y: 0, fg: FG_COLOR, bg: BG_COLOR, bold: false, underline: false, inverse: false,
            autowrap: true, pending_wrap: false }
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
const CR: u8 = 0x0d;
const CAN: u8 = 0x18;
const SUB: u8 = 0x1a;
const ESC: u8 = 0x1b;

/// Parameters that a control sequence can have, the greatest value of one, and the bytes
/// that it can have after `ESC [`. ECMA-48 sets no limits: these are ours.
const CSI_PARAMETERS: usize = 16;
const CSI_GREATEST: u16 = 9999;
const CSI_BYTES: usize = 255;

/// A control sequence (ECMA-48, section 5.4) as far as it has been read.
#[derive(Clone, Copy)]
struct ControlSequence {
    parameters: [u16; CSI_PARAMETERS],
    /// The parameter that digits go to.
    last: usize,
    bytes: usize,
    /// It began with `?`, so it is one of DEC's own.
    private: bool,
    /// It has something that is not understood, so it is only read to its end.
    ignored: bool,
}

impl ControlSequence {
    const EMPTY: Self = Self { parameters: [0; CSI_PARAMETERS], last: 0, bytes: 0, private: false, ignored: false };

    /// Take a byte before the final one.
    fn push(&mut self, byte: u8) {
        match byte {
            b'0'..=b'9' => {
                let value = &mut self.parameters[self.last];
                *value = value.saturating_mul(10).saturating_add(u16::from(byte - b'0')).min(CSI_GREATEST);
            }
            b';' if self.last + 1 < CSI_PARAMETERS => self.last += 1,
            b'?' if self.bytes == 0 => self.private = true,
            _ => self.ignored = true,
        }
        self.bytes = self.bytes.saturating_add(1);
    }

    fn parameters(&self) -> &[u16] { &self.parameters[..=self.last] }

    /// A count or a position, for which nothing and 0 both mean 1.
    fn count(&self, index: usize) -> usize { usize::from(self.parameters[index]).max(1) }
}

/// What the next byte belongs to.
#[derive(Clone, Copy)]
enum Parser {
    Text,
    Escape,
    Control(ControlSequence),
    /// An operating system command: xterm's `ESC ]`.
    Command,
    /// The same, right after an ESC that may end it.
    CommandEscape,
}

/// A terminal: a grid of cells, and the parser of the bytes that change it.
///
/// It follows ECMA-48, DEC's VT100 User Guide, and the page XTerm Control Sequences.
pub struct TermEmu {
    cols: usize,
    rows: usize,
    /// The screen that is shown, row by row.
    cells: Vec<Cell>,
    cursor_x: usize,
    cursor_y: usize,
    /// The last column is filled, and the next graphic begins a new row.
    pending_wrap: bool,
    fg: Color,
    bg: Color,
    bold: bool,
    underline: bool,
    inverse: bool,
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
    cursor_visible: bool,
    application_cursor_keys: bool,
    bracketed_paste: bool,
    wide_cells: bool,
    parser: Parser,
    /// An unfinished UTF-8 character.
    utf8: [u8; 4],
    utf8_len: usize,
    osc: Vec<u8>,
    osc_too_long: bool,
    title: String,
    view_offset: usize,
    scroll_generation: u64,
    screen_generation: u64,
    pub scrollback: Scrollback,
    /// Answers to the program's questions, for the owner to send.
    pub replies: VecDeque<u8>,
}

/// Every eighth column has a tab stop at the start, but not the first (VT100 User Guide).
fn usual_tab_stop(column: usize) -> bool { column != 0 && column % 8 == 0 }

/// A screen in another size, with the text that fits, from the top left.
fn resized(cells: &[Cell], cols: usize, new_cols: usize, new_rows: usize) -> Vec<Cell> {
    let mut result = vec![Cell::blank(); new_cols * new_rows];
    let width = cols.min(new_cols);
    for (new, old) in result.chunks_exact_mut(new_cols).zip(cells.chunks_exact(cols)) {
        new[..width].copy_from_slice(&old[..width]);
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

fn is_combining(ch: char) -> bool {
    let code = u32::from(ch);
    if code < COMBINING[0].0 { return false; }
    let after = COMBINING.partition_point(|&(first, _)| first <= code);
    COMBINING[after - 1].1 >= code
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
            fg: start.fg,
            bg: start.bg,
            bold: start.bold,
            underline: start.underline,
            inverse: start.inverse,
            scroll_top: 0,
            scroll_bottom: rows - 1,
            tab_stops: (0..cols).map(usual_tab_stop).collect(),
            saved_cursor: start,
            main_screen: None,
            alternate: false,
            autowrap: start.autowrap,
            cursor_visible: true,
            application_cursor_keys: false,
            bracketed_paste: false,
            wide_cells: false,
            parser: Parser::Text,
            utf8: [0; 4],
            utf8_len: 0,
            osc: Vec::new(),
            osc_too_long: false,
            title: String::from("Terminal"),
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

    /// Change the size. Both screens keep the text that fits, from the top left.
    pub fn resize(&mut self, new_cols: usize, new_rows: usize) {
        let (cols, rows) = (new_cols.max(1), new_rows.max(1));
        if (cols, rows) == (self.cols, self.rows) { return; }
        let fit = |cursor: &mut SavedCursor| {
            cursor.x = cursor.x.min(cols - 1);
            cursor.y = cursor.y.min(rows - 1);
            cursor.pending_wrap = false;
        };
        self.cells = resized(&self.cells, self.cols, cols, rows);
        if let Some(main) = &mut self.main_screen {
            main.cells = resized(&main.cells, self.cols, cols, rows);
            (main.scroll_top, main.scroll_bottom) = (0, rows - 1);
            fit(&mut main.cursor);
            fit(&mut main.saved_cursor);
        }
        fit(&mut self.saved_cursor);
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
            _ if matches!(byte, CAN | SUB) => self.parser = Parser::Text,
            Parser::Escape => self.escape(byte),
            Parser::Control(sequence) => match byte {
                ESC => self.parser = Parser::Escape,
                0x40..=0x7e => {
                    let sequence = *sequence;
                    self.parser = Parser::Text;
                    if !sequence.ignored && sequence.bytes < CSI_BYTES { self.control(byte, &sequence); }
                }
                _ => sequence.push(byte),
            },
            Parser::Command => match byte {
                BEL => self.end_command(),
                ESC => self.parser = Parser::CommandEscape,
                _ => self.osc_byte(byte),
            },
            Parser::CommandEscape => match byte {
                b'\\' | BEL => self.end_command(),
                b'c' => self.reset(),
                // This ESC may be the one that ends it.
                ESC => self.osc_byte(ESC),
                _ => {
                    self.osc_byte(ESC);
                    self.osc_byte(byte);
                    self.parser = Parser::Command;
                }
            },
        }
    }

    fn end_command(&mut self) {
        self.finish_osc();
        self.parser = Parser::Text;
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
            LF => {
                self.index(false);
                self.cursor_x = 0;
            }
            CR => self.move_to(0, self.cursor_y),
            BS => self.move_to(self.cursor_x.saturating_sub(1), self.cursor_y),
            HT => {
                let stop = (self.cursor_x + 1..self.cols).find(|&x| self.tab_stops[x]);
                self.move_to(stop.unwrap_or(self.cols - 1), self.cursor_y);
            }
            ESC => self.parser = Parser::Escape,
            0..=0x1f | 0x7f => {}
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
            b']' => {
                self.osc.clear();
                self.osc_too_long = false;
                self.parser = Parser::Command;
            }
            b'D' => self.index(false),
            b'M' => self.index(true),
            b'H' => self.tab_stops[self.cursor_x] = true,
            b'7' => self.saved_cursor = self.cursor_state(),
            b'8' => self.restore_cursor(self.saved_cursor),
            b'c' => self.reset(),
            // No sequence has an ESC in it, so another begins here.
            ESC => self.parser = Parser::Escape,
            _ => {}
        }
    }

    /// Carry out a control sequence. The names are ECMA-48's, DEC's, and xterm's.
    fn control(&mut self, last: u8, sequence: &ControlSequence) {
        let first = sequence.parameters[0];
        if sequence.private {
            if matches!(last, b'h' | b'l') {
                for &mode in sequence.parameters() { self.private_mode(mode, last == b'h'); }
            }
            return;
        }
        let (x, y, n) = (self.cursor_x, self.cursor_y, sequence.count(0));
        match last {
            // CUP and HVP, CUU, CUD, CUF, CUB, CHA, and VPA.
            b'H' | b'f' => self.move_to(sequence.count(1) - 1, n - 1),
            b'A' => self.move_to(x, y.saturating_sub(n)),
            b'B' => self.move_to(x, y + n),
            b'C' => self.move_to(x + n, y),
            b'D' => self.move_to(x.saturating_sub(n), y),
            b'G' => self.move_to(n - 1, y),
            b'd' => self.move_to(x, n - 1),
            // ED and EL.
            b'J' => self.erase_display(first),
            b'K' => {
                let row = y * self.cols;
                self.pending_wrap = false;
                match first {
                    0 => self.cells[row + x..row + self.cols].fill(Cell::blank()),
                    1 => self.cells[row..=row + x].fill(Cell::blank()),
                    2 => self.cells[row..row + self.cols].fill(Cell::blank()),
                    _ => {}
                }
            }
            // IL and DL.
            b'L' | b'M' => {
                self.pending_wrap = false;
                if (self.scroll_top..=self.scroll_bottom).contains(&y) {
                    self.scroll_region(y, self.scroll_bottom, n, last == b'L');
                    self.cursor_x = 0;
                }
            }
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
            // DA: a VT100 with the advanced video option.
            b'c' if first == 0 => self.reply("\x1b[?1;2c"),
            // XTWINOPS. The size in pixels is not known here.
            b't' => match sequence.parameters() {
                [14] => self.reply("\x1b[4;0;0t"),
                [18, ..] => self.reply(&format!("\x1b[8;{};{}t", self.rows, self.cols)),
                _ => {}
            },
            b'm' => self.select_rendition(sequence.parameters()),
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

    fn private_mode(&mut self, mode: u16, on: bool) {
        match mode {
            1 => self.application_cursor_keys = on,
            7 => {
                self.autowrap = on;
                self.pending_wrap = false;
            }
            25 => self.cursor_visible = on,
            1049 => self.alternate_screen_mode(on),
            2004 => self.bracketed_paste = on,
            _ => {}
        }
    }

    fn erase_display(&mut self, part: u16) {
        self.pending_wrap = false;
        let cursor = self.cursor_y * self.cols + self.cursor_x;
        let erased = match part {
            0 => cursor..self.cells.len(),
            1 => 0..cursor + 1,
            2 | 3 => {
                self.move_to(0, 0);
                0..self.cells.len()
            }
            _ => return,
        };
        if erased.len() == self.cells.len() { self.screen_generation = self.screen_generation.wrapping_add(1); }
        self.cells[erased].fill(Cell::blank());
    }

    /// SGR.
    fn select_rendition(&mut self, parameters: &[u16]) {
        let mut rest = parameters;
        while let Some((&code, after)) = rest.split_first() {
            rest = after;
            match code {
                0 => {
                    (self.fg, self.bg) = (FG_COLOR, BG_COLOR);
                    (self.bold, self.underline, self.inverse) = (false, false, false);
                }
                1 | 22 => self.bold = code == 1,
                4 | 24 => self.underline = code == 4,
                7 | 27 => self.inverse = code == 7,
                39 => self.fg = FG_COLOR,
                49 => self.bg = BG_COLOR,
                38 | 48 => {
                    let color;
                    (color, rest) = match *after {
                        [5, index, ref after @ ..] => (Self::indexed_color(index), after),
                        [2, r, g, b, ref after @ ..] => (Self::direct_color(r, g, b), after),
                        // The rest is the beginning of a color.
                        [2 | 5, ..] => (None, &[][..]),
                        _ => (None, after),
                    };
                    if let Some(color) = color { *(if code == 38 { &mut self.fg } else { &mut self.bg }) = color; }
                }
                30..=37 => self.fg = Self::indexed_color(code - 30).unwrap_or(self.fg),
                40..=47 => self.bg = Self::indexed_color(code - 40).unwrap_or(self.bg),
                90..=97 => self.fg = Self::indexed_color(code - 90 + 8).unwrap_or(self.fg),
                100..=107 => self.bg = Self::indexed_color(code - 100 + 8).unwrap_or(self.bg),
                _ => {}
            }
        }
    }

    fn direct_color(r: u16, g: u16, b: u16) -> Option<Color> {
        Some(Color::rgb(u8::try_from(r).ok()?, u8::try_from(g).ok()?, u8::try_from(b).ok()?))
    }

    /// Go to the next row if the last graphic filled its own.
    fn wrap(&mut self) {
        if core::mem::take(&mut self.pending_wrap) {
            self.index(false);
            self.cursor_x = 0;
        }
    }

    /// Go on after graphics that end before this column.
    fn advance_to(&mut self, x: usize) {
        self.cursor_x = x.min(self.cols - 1);
        self.pending_wrap = x >= self.cols && self.autowrap;
    }

    /// Put graphics of ASCII on the screen, as many at once as the row takes.
    fn put_ascii(&mut self, text: &[u8]) {
        let style = self.erase_cell();
        let mut rest = text;
        while !rest.is_empty() {
            self.wrap();
            let (now, later) = rest.split_at(rest.len().min(self.cols - self.cursor_x));
            let start = self.cursor_y * self.cols + self.cursor_x;
            for (cell, &byte) in self.cells[start..start + now.len()].iter_mut().zip(now) {
                *cell = Cell { ch: char::from(byte), ..style };
            }
            self.advance_to(self.cursor_x + now.len());
            rest = later;
        }
    }

    /// Put a character on the screen, unless it only adds to the one before it.
    fn put_char(&mut self, ch: char) {
        if !is_combining(ch) { self.put_graphic(ch, None); }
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
        let style = self.erase_cell();
        let at = self.cursor_y * self.cols + self.cursor_x;
        self.cells[at] = Cell { ch, raw_byte, ..style };
        if wide { self.cells[at + 1] = style; }
        self.advance_to(self.cursor_x + 1 + usize::from(wide));
    }

    fn cursor_state(&self) -> SavedCursor {
        SavedCursor { x: self.cursor_x, y: self.cursor_y, fg: self.fg, bg: self.bg,
            bold: self.bold, underline: self.underline, inverse: self.inverse, autowrap: self.autowrap, pending_wrap: self.pending_wrap }
    }

    fn restore_cursor(&mut self, saved: SavedCursor) {
        self.cursor_x = saved.x.min(self.cols - 1);
        self.cursor_y = saved.y.min(self.rows - 1);
        self.fg = saved.fg;
        self.bg = saved.bg;
        self.bold = saved.bold;
        self.underline = saved.underline;
        self.inverse = saved.inverse;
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

    fn erase_cell(&self) -> Cell {
        Cell { ch: ' ', raw_byte: None, fg: self.fg, bg: self.bg, bold: self.bold, underline: self.underline, inverse: self.inverse }
    }

    fn scroll_region(&mut self, top: usize, bottom: usize, count: usize, down: bool) {
        let n = count.min(bottom - top + 1);
        if n != 0 { self.scroll_generation = self.scroll_generation.wrapping_add(1); }
        let start = top * self.cols;
        let end = (bottom + 1) * self.cols;
        let shift = n * self.cols;
        let blank = self.erase_cell();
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
            if !self.alternate && self.scroll_top == 0 && self.scroll_bottom == self.rows - 1 {
                if self.scrollback.lines.len() == 1000 { self.scrollback.lines.pop_front(); }
                self.scrollback.lines.push_back(self.cells[..self.cols].to_vec());
            }
            self.scroll_region(self.scroll_top, self.scroll_bottom, 1, false);
        } else { self.cursor_y = (self.cursor_y + 1).min(self.rows - 1); }
    }

    fn edit_characters(&mut self, cmd: u8, count: usize) {
        let start = self.cursor_y * self.cols + self.cursor_x;
        let end = (self.cursor_y + 1) * self.cols;
        let n = count.min(self.cols - self.cursor_x);
        let blank = self.erase_cell();
        match cmd {
            b'@' => {
                self.cells.copy_within(start..end - n, start + n);
                self.cells[start..start + n].fill(blank);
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

    fn osc_byte(&mut self, byte: u8) {
        if self.osc.len() < 512 { self.osc.push(byte); } else { self.osc_too_long = true; }
    }

    fn finish_osc(&mut self) {
        if !self.osc_too_long && (self.osc.starts_with(b"0;") || self.osc.starts_with(b"2;")) {
            self.title = String::from_utf8_lossy(&self.osc[2..]).into_owned();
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
