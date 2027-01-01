//! What the pane of a terminal multiplexer needs besides: the colors as the program named them, the
//! kinds of underlines, links, which rows go on in the next one, and word of what the program asks
//! of its terminal. The owner keeps the history: it takes the rows that left the screen.
use super::*;

// The bits that a pane's cell has besides: which of its two colors is one of 24 bits, and faint text.
const FG_FIXED: u8 = 32;
const BG_FIXED: u8 = 64;
const FAINT: u8 = 128;

// The kinds of the other inks. An ink has its number in the first byte of the color, and its kind in
// the second one. A place in which nothing was put since the last erasure has a kind of its own.
const DEFAULT: u8 = 0;
const BASIC: u8 = 1;
const INDEXED: u8 = 2;
const NOTHING: u8 = 3;

/// An ink in the place of a color.
fn kept(ink: Ink) -> Color {
    match ink {
        Ink::Default => Color::rgb(0, DEFAULT, 0),
        Ink::Basic(index) => Color::rgb(index, BASIC, 0),
        Ink::Indexed(index) => Color::rgb(index, INDEXED, 0),
        Ink::Fixed(color) => color,
    }
}

fn ink(color: Color, fixed: bool) -> Ink {
    match color.g {
        _ if fixed => Ink::Fixed(color),
        BASIC => Ink::Basic(color.r),
        INDEXED => Ink::Indexed(color.r),
        _ => Ink::Default,
    }
}

fn fixed(ink: Ink, bit: u8) -> u8 { if matches!(ink, Ink::Fixed(_)) { bit } else { 0 } }

/// How many characters a cell of a pane can have besides its first one, and how many bytes all of them can take.
pub const MARKS: usize = 6;
const MOST_BYTES: usize = 21;
const JOINER: char = '\u{200d}';
/// It asks for the form of a character as a picture, which is two columns wide.
const PICTURE: char = '\u{fe0f}';

/// Two of these make a flag.
pub fn is_regional(ch: char) -> bool { matches!(ch, '\u{1f1e6}'..='\u{1f1ff}') }

/// Whether a character becomes a part of the one before it: `last` is what came right before.
pub fn joins(first: char, last: char, ch: char) -> bool {
    bu_locale::wcwidth(ch) == 0 || last == JOINER || matches!(ch, '\u{1f3fb}'..='\u{1f3ff}') && !first.is_ascii() || is_regional(ch) && is_regional(last)
}

/// Whether a character with these marks takes two columns, whatever it takes without them.
pub fn widens(marks: &[char]) -> bool { marks.iter().any(|&mark| mark == PICTURE || mark != '\0' && bu_locale::wcwidth(mark) > 0) }

/// What few cells of a pane have. A cell has its place in the list of the pane.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Rare {
    pub marks: [char; MARKS],
    /// The color of the underline.
    pub line_ink: Ink,
    /// The kind of underline, if it is not a single line: 2 is two, 3 a curly, 4 a dotted, and 5 a dashed one.
    pub line: u8,
    pub overline: bool,
    pub hidden: bool,
    /// The text that filled the row goes on in the next one. The last cell of a row has this.
    pub continues: bool,
    /// The number of a link, for `TermEmu::link`, or 0.
    pub link: u32,
    /// The number of a picture that lies here, or 0, and which of its rows.
    pub picture: u32,
    pub piece: u16,
}

/// What a program asked for that is its multiplexer's to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Notice {
    Bell,
    /// The title of the pane (OSC 0 and 2), or a name for its window (`ESC k`).
    Title(Vec<u8>),
    Name(Vec<u8>),
    /// Its working directory (OSC 7).
    Path(Vec<u8>),
    /// Text for the clipboard, in base64, and which one (OSC 52), and whether the string ended with BEL.
    Clipboard(Vec<u8>, Vec<u8>, bool),
    /// A name for the color of text (10), background (11), or the cursor (12) that is no number.
    ColorName(u8, Vec<u8>),
    /// What is for the terminal outside (`DCS tmux;`).
    Outside(Vec<u8>),
    /// The history is to go (ED 3).
    ForgetHistory,
    /// From here on, what only screen's terminal has: a message for the terminals that show the window (PM), or
    /// for all of them (`ESC !`).
    Message(Vec<u8>),
    Global(Vec<u8>),
    /// A bell to be seen (`ESC g`).
    Flash,
    /// A command (OSC 83).
    Command(Vec<u8>),
    /// Another size of the window in columns and rows (XTWINOPS 8, DECCOLM).
    Resize(usize, usize),
}

/// A row of a picture that is on the screen: where it begins, and how many columns it has.
pub struct Strip<'a> {
    pub number: u32,
    pub picture: &'a Arc<Picture>,
    pub piece: usize,
    pub x: usize,
    pub y: usize,
    pub w: usize,
}

/// The main screen, which is also there behind the alternate one.
pub struct Main<'a> {
    pub cells: &'a [Cell],
    pub cursor: (usize, usize),
    /// Whether the next graphic begins a new row.
    pub is_full: bool,
}

pub(super) struct Pane {
    /// Rows that left the main screen.
    pub left: Rows,
    pub notices: Vec<Notice>,
    /// The first one is the rare thing that most cells have: nothing.
    rares: Vec<Rare>,
    places: BTreeMap<Rare, u16>,
    /// How often the list began anew, and how many looks go without a place before it does that again.
    rares_anew: usize,
    rares_wait: usize,
    /// The names and the addresses of links, of which the oldest go, and how many went already.
    links: VecDeque<(Vec<u8>, Vec<u8>)>,
    links_gone: u32,
    link_bytes: usize,
    link_places: BTreeMap<(Vec<u8>, Vec<u8>), u32>,
    /// The colors of text and background that the program set (OSC 10 and 11), and those outside.
    pub colors: [Option<Color>; 2],
    pub outside: [Option<Color>; 2],
    pub alternate_allowed: bool,
    pub keeps_cleared: bool,
    /// How keys with modifiers are told (XTMODKEYS 4): 0, 1, or 2.
    pub key_mode: u8,
    /// It answers and obeys as screen's terminal does (`screen.rs`), and not as tmux's.
    pub is_screen: bool,
    /// Erased places have the usual background, and not that of the pen.
    pub erases_plain: bool,
    /// The pictures on both screens, the oldest first, and how many there were.
    pictures: Vec<(u32, Arc<Picture>)>,
    picture_count: u32,
    picture_bytes: usize,
    /// With so many of them, those that are on no screen any more are looked for.
    pictures_due: usize,
    /// The size of a cell in pixels.
    pub cell: (usize, usize),
}

/// A VT340 with 80 columns has cells of 10 by 20, but most fonts have more pixels now.
const CELL: (usize, usize) = (16, 32);
/// So many bytes of pictures a pane has at once, which are more than the biggest one takes. With more, the oldest go until a quarter
/// of that is free.
const PICTURES: usize = 1 << 26;
/// Fewer pictures are not worth a look at the screens.
const FEW_PICTURES: usize = 64;
/// If fewer places than this come free when the list of rare looks begins anew, so many looks go without one: else a screen that
/// is full of them would have the list made anew for each character.
const FEW_PLACES: usize = 1 << 12;

/// Rows of a screen, each as far as something is in it.
#[derive(Default)]
pub struct Rows {
    cells: Vec<Cell>,
    ends: Vec<usize>,
}

impl Rows {
    pub(super) fn push(&mut self, row: &[Cell]) {
        self.cells.extend_from_slice(row);
        self.ends.push(self.cells.len());
    }

    pub fn len(&self) -> usize { self.ends.len() }
    pub fn is_empty(&self) -> bool { self.ends.is_empty() }
    pub fn clear(&mut self) { (self.cells.clear(), self.ends.clear()); }

    pub fn iter(&self) -> impl Iterator<Item = &[Cell]> {
        let mut start = 0;
        self.ends.iter().map(move |&end| &self.cells[core::mem::replace(&mut start, end)..end])
    }
}

/// So many links a pane knows, and so many bytes of them. Text with an older one has none.
const LINKS: usize = 20_000;
const LINK_BYTES: usize = 1 << 24;

impl Pane {
    pub fn new() -> Self {
        Self {
            left: Rows::default(), notices: Vec::new(), rares: vec![Rare::default()], places: BTreeMap::new(), rares_anew: 0, rares_wait: 0, links: VecDeque::new(), links_gone: 0,
            link_bytes: 0, link_places: BTreeMap::new(),
            colors: [None; 2], outside: [None; 2], alternate_allowed: true, keeps_cleared: true, key_mode: 0, is_screen: false, erases_plain: false, pictures: Vec::new(), picture_count: 0,
            picture_bytes: 0, pictures_due: FEW_PICTURES, cell: CELL,
        }
    }

    /// The links stay, because rows of the history can have them.
    pub fn after_reset(self: Box<Self>) -> Box<Self> { Box::new(Self { key_mode: 0, colors: [None; 2], ..*self }) }

    pub fn space(&self, pen: &Pen) -> Cell {
        let faint = if pen.faint { FAINT } else { 0 };
        Cell {
            ch: ' ', more: pen.place, fg: kept(pen.fg), bg: kept(pen.bg), bold: pen.bold, underline: pen.underline,
            inverse: pen.inverse, flags: pen.flags | faint | fixed(pen.fg, FG_FIXED) | fixed(pen.bg, BG_FIXED),
        }
    }

    pub fn rare(&self, cell: &Cell) -> Rare {
        let rare = self.rares.get(usize::from(cell.more)).copied().unwrap_or_default();
        if cell.flags & MARKED != 0 { rare } else { Rare { marks: ['\0'; MARKS], ..rare } }
    }

    fn new_link(&mut self, link: (Vec<u8>, Vec<u8>)) -> u32 {
        let Some(place) = self.links_gone.checked_add(self.links.len() as u32 + 1) else { return 0 };
        self.link_bytes += link.0.len() + link.1.len();
        // Text without a name for its link has one of its own, and so nobody looks for that.
        if !link.0.is_empty() { self.link_places.insert(link.clone(), place); }
        self.links.push_back(link);
        while self.links.len() > LINKS || self.link_bytes > LINK_BYTES {
            let Some(oldest) = self.links.pop_front() else { break };
            self.link_bytes -= oldest.0.len() + oldest.1.len();
            self.links_gone += 1;
            if !oldest.0.is_empty() { self.link_places.remove(&oldest); }
        }
        place
    }

    pub fn place(&mut self, rare: Rare) -> u16 {
        if rare == Rare::default() { return 0; }
        if let Some(&place) = self.places.get(&rare) { return place; }
        let Ok(place) = u16::try_from(self.rares.len()) else { return 0 };
        self.rares.push(rare);
        self.places.insert(rare, place);
        place
    }
}

pub(super) fn erased(bg: Ink) -> Cell {
    let nothing = Color::rgb(0, if bg == Ink::Default { NOTHING } else { DEFAULT }, 0);
    Cell { fg: nothing, bg: kept(bg), flags: fixed(bg, BG_FIXED), ..Cell::blank() }
}

/// The cells of a row up to the last one in which something was put, or that says that the text goes on.
pub fn used(row: &[Cell]) -> &[Cell] {
    let has = |cell: &Cell| cell.is_written() | (cell.more != 0);
    let mut end = row.len();
    // Most rows end in many empty cells: look at eight at once.
    while end >= 8 && !row[end - 8..end].iter().fold(false, |any, cell| any | has(cell)) { end -= 8; }
    &row[..row[..end].iter().rposition(has).map_or(0, |last| last + 1)]
}

/// A place in which nothing was put.
pub fn unwritten() -> Cell { erased(Ink::Default) }

/// A character with all that it can have, to put back in a pane what its owner kept.
#[derive(Clone, Copy, Debug)]
pub struct Drawn {
    pub ch: char,
    pub fg: Ink,
    pub bg: Ink,
    pub bold: bool,
    pub faint: bool,
    pub italic: bool,
    pub struck: bool,
    pub blinks: bool,
    pub inverse: bool,
    pub underline: bool,
    pub rare: Rare,
}

/// These are for the cells of a pane.
impl Cell {
    /// The colors as the program named them.
    pub fn fg_ink(&self) -> Ink { ink(self.fg, self.flags & FG_FIXED != 0) }
    pub fn bg_ink(&self) -> Ink { ink(self.bg, self.flags & BG_FIXED != 0) }
    pub fn faint(&self) -> bool { self.flags & FAINT != 0 }
    /// Whether something is here, if only a space or a color.
    pub fn is_written(&self) -> bool { (self.flags & FG_FIXED != 0) | (self.fg.g != NOTHING) }
    /// Whether it has something that `TermEmu::rare` tells.
    pub fn is_rare(&self) -> bool { self.more != 0 }
    /// Whether it has a character, and nothing else.
    pub fn is_plain(&self) -> bool {
        let named = |color: Color| (color.g == BASIC) | (color.g == INDEXED);
        !((self.more != 0) | (self.flags != 0) | self.bold | self.underline | self.inverse | named(self.fg) | named(self.bg))
    }
}

impl TermEmu {
    /// The terminal of a multiplexer's pane. It keeps no history: the owner takes the rows that leave
    /// the screen from `left_rows`, and asks for `notices`.
    pub fn new_pane(cols: usize, rows: usize) -> Self {
        let mut pane = Self { pane: Some(Box::new(Pane::new())), charsets: Charsets::PLAIN, title: String::new(), ..Self::new_wide(cols, rows) };
        pane.cells.fill(erased(Ink::Default));
        pane
    }

    /// Whether programs get an alternate screen, and whether a screen that is cleared goes to the history.
    pub fn allow(&mut self, alternate: bool, keeps_cleared: bool) {
        if let Some(pane) = &mut self.pane { (pane.alternate_allowed, pane.keeps_cleared) = (alternate, keeps_cleared); }
    }

    /// The colors of the terminal outside, for programs that ask.
    pub fn set_outside_colors(&mut self, colors: [Option<Color>; 2]) {
        if let Some(pane) = &mut self.pane { pane.outside = colors; }
    }

    pub fn notices(&mut self) -> Vec<Notice> { self.pane.as_mut().map_or(Vec::new(), |pane| core::mem::take(&mut pane.notices)) }
    pub fn rare(&self, cell: &Cell) -> Rare { self.pane.as_ref().map_or(Rare::default(), |pane| pane.rare(cell)) }
    /// The name and the address of a link.
    pub fn link(&self, number: u32) -> Option<(&[u8], &[u8])> {
        let pane = self.pane.as_ref()?;
        let (name, address) = pane.links.get(number.checked_sub(pane.links_gone)?.checked_sub(1)? as usize)?;
        Some((name, address))
    }

    /// The colors that the program gave to text and background.
    pub fn own_colors(&self) -> [Option<Color>; 2] { self.pane.as_ref().map_or([None; 2], |pane| pane.colors) }
    /// What a program made of one of the 256 colors.
    pub fn changed_color(&self, index: u8) -> Option<Color> {
        self.palette.as_ref().map(|palette| palette[usize::from(index)]).filter(|&color| color != Self::indexed_color(index))
    }

    pub fn has_changed_colors(&self) -> bool { self.palette.is_some() }
    /// How often the list of rare looks began anew, and how many it has.
    pub fn rare_count(&self) -> (usize, usize) { self.pane.as_ref().map_or((0, 0), |pane| (pane.rares_anew, pane.rares.len())) }
    /// Whether equal cells look the same as when the count was this one: the list only grew.
    pub fn looks_as_with(&self, (anew, count): (usize, usize)) -> bool { let now = self.rare_count(); anew == now.0 && count <= now.1 }

    /// A row of the screen.
    pub fn row(&self, y: usize) -> &[Cell] { &self.cells[y * self.cols..(y + 1) * self.cols] }

    pub fn cell_size(&self) -> (usize, usize) { self.pane.as_ref().map_or(CELL, |pane| pane.cell) }
    pub fn insert_mode(&self) -> bool { self.insert }
    pub fn origin_mode(&self) -> bool { self.origin }
    pub fn autowrap(&self) -> bool { self.autowrap }
    pub fn keypad_mode(&self) -> bool { self.application_keypad }
    pub fn key_mode(&self) -> u8 { self.pane.as_ref().map_or(0, |pane| pane.key_mode) }
    pub fn mouse_mode(&self) -> u16 { self.mouse }
    pub fn decimal_mouse(&self) -> bool { self.decimal_mouse }
    pub fn takes_focus(&self) -> bool { self.focus_reports }
    /// Whether the next graphic begins a new row.
    pub fn row_is_full(&self) -> bool { self.pending_wrap }
    pub fn scroll_rows(&self) -> (usize, usize) { (self.scroll_top, self.scroll_bottom) }
    pub fn tab_stops(&self) -> impl Iterator<Item = usize> + '_ { (0..self.cols).filter(|&x| self.tab_stops[x]) }
    /// Whether a sequence or a character has begun and not ended.
    pub fn is_midway(&self) -> bool { self.utf8_len != 0 || self.is_in_sequence() }
    pub fn is_in_sequence(&self) -> bool { !matches!(self.parser, Parser::Text) }
    /// Where in the last bytes the sequence began that `is_in_sequence` is about. Nothing says that it
    /// began before them.
    pub fn sequence_start(&self) -> Option<usize> { self.sequence_at.filter(|_| self.is_in_sequence()) }

    pub fn main(&self) -> Main<'_> {
        match &self.main_screen {
            Some(main) => Main { cells: &main.cells, cursor: (main.cursor.x, main.cursor.y as usize), is_full: main.cursor.pending_wrap },
            None => Main { cells: &self.cells, cursor: self.cursor(), is_full: self.pending_wrap },
        }
    }

    /// Take another size. `main` is the main screen in this size, whose rows the owner laid out anew,
    /// and the row of the alternate one that has the cursor stays. A cursor after the last column
    /// is that of a full row.
    pub fn refit(&mut self, cols: usize, rows: usize, main: Vec<Cell>, cursor: (usize, usize)) {
        debug_assert_eq!(main.len(), cols * rows);
        let bottom = rows - 1;
        let is_full = cursor.0 == cols;
        let cursor = (cursor.0 - usize::from(is_full), cursor.1);
        if let Some(screen) = &mut self.main_screen {
            (screen.cells, screen.scroll_top, screen.scroll_bottom) = (main.into(), 0, bottom);
            (screen.cursor.x, screen.cursor.y, screen.cursor.pending_wrap) = (cursor.0, cursor.1 as isize, is_full);
            let up = (self.cursor_y + 1).saturating_sub(rows);
            self.cells = resized(self.cells.chunks_exact(self.cols).skip(up), cols, rows, true, erased(Ink::Default)).into();
            self.cursor_y -= up;
        } else {
            self.cells = main.into();
            (self.cursor_x, self.cursor_y) = cursor;
        }
        (self.cols, self.rows) = (cols, rows);
        (self.scroll_top, self.scroll_bottom, self.left, self.right) = (0, bottom, 0, cols - 1);
        self.tab_stops.extend((self.tab_stops.len()..cols).map(usual_tab_stop));
        let is_full = is_full && self.main_screen.is_none();
        self.move_to(self.cursor_x, self.cursor_y);
        self.pending_wrap = is_full;
    }

    /// Add the cell for a character that the owner kept to those of a new screen.
    pub fn add_cell(&mut self, drawn: &Drawn, made: &mut Vec<Cell>) {
        let Drawn { ch, fg, bg, rare, .. } = *drawn;
        let bit = |on: bool, bit: u8| if on { bit } else { 0 };
        let flags = bit(drawn.italic, ITALIC) | bit(drawn.struck, STRUCK) | bit(drawn.blinks, BLINK) | bit(drawn.faint, FAINT)
            | bit(rare.marks[0] != '\0', MARKED) | fixed(fg, FG_FIXED) | fixed(bg, BG_FIXED);
        let more = self.rare_place(rare, made);
        made.push(Cell { ch, more, fg: kept(fg), bg: kept(bg), bold: drawn.bold, underline: drawn.underline, inverse: drawn.inverse, flags });
    }

    /// Say with the last cell of those of a new screen, which ends a row, that its text goes on in the next one.
    pub fn continue_last(&mut self, made: &mut [Cell]) {
        let Some(last) = made.last() else { return };
        let more = self.rare_place(Rare { continues: true, ..self.rare(last) }, made);
        if let Some(last) = made.last_mut() { last.more = more; }
    }

    /// The place of something rare. `made` are cells that have places and are on no screen yet.
    pub(super) fn rare_place(&mut self, rare: Rare, made: &mut [Cell]) -> u16 {
        let Some(pane) = &mut self.pane else { return 0 };
        if pane.rares.len() > usize::from(u16::MAX) && rare != Rare::default() && !pane.places.contains_key(&rare) {
            if pane.rares_wait > 0 {
                pane.rares_wait -= 1;
                return 0;
            }
            self.renew_rares(made);
        }
        self.pane.as_mut().map_or(0, |pane| pane.place(rare))
    }

    /// Begin the list of rare looks anew, with those that something still has. All that has a place in it gets its new one here:
    /// the cells of both screens, those that left and those that are `made`, the pen, and the pens that were saved.
    fn renew_rares(&mut self, made: &mut [Cell]) {
        let Some(pane) = &mut self.pane else { return };
        let all = core::mem::replace(&mut pane.rares, vec![Rare::default()]);
        pane.places.clear();
        pane.rares_anew += 1;
        let mut left = core::mem::take(&mut pane.left);
        let mut pens = vec![&mut self.pen, &mut self.saved_cursor.pen];
        let mut cells: Vec<&mut [Cell]> = vec![&mut self.cells, &mut left.cells, made];
        if let Some(main) = &mut self.main_screen {
            pens.extend([&mut main.cursor.pen, &mut main.saved_cursor.pen]);
            cells.push(&mut main.cells);
        }
        let places = pens.into_iter().map(|pen| &mut pen.place).chain(cells.into_iter().flatten().map(|cell| &mut cell.more));
        for place in places.filter(|place| **place != 0) {
            *place = pane.place(all.get(usize::from(*place)).copied().unwrap_or_default());
        }
        pane.left = left;
        pane.rares_wait = if pane.rares.len() + FEW_PLACES > usize::from(u16::MAX) { FEW_PLACES } else { 0 };
    }

    /// The pen has another look that is rare.
    pub(super) fn settle_pen(&mut self) {
        if self.pane.is_none() { return; }
        let Pen { rare, hidden, overline, line, .. } = self.pen;
        self.pen.place = self.rare_place(Rare { hidden, overline, line: if line > 1 { line } else { 0 }, ..rare }, &mut []);
    }

    /// The rows that left the screen since the last time, in exchange for memory for the next ones.
    pub fn left_rows(&mut self, spare: Rows) -> Rows {
        let Some(pane) = &mut self.pane else { return spare };
        core::mem::replace(&mut pane.left, spare)
    }

    /// The row of the cursor goes on in the next one.
    pub(super) fn continue_row(&mut self) {
        let Some(pane) = &self.pane else { return };
        let end = (self.cursor_y + 1) * self.cols - 1;
        let rare = Rare { continues: true, ..pane.rare(&self.cells[end]) };
        self.cells[end].more = self.rare_place(rare, &mut []);
    }

    /// DA: that of the usual terminal, and for a pane the number for sixels too.
    pub(super) fn attributes(&self) -> &'static str { if self.pane.is_some() && !self.is_screen() { "\x1b[?1;2;4c" } else { ATTRIBUTES } }

    /// The size of a cell in pixels, for programs that ask, and for the next pictures.
    pub fn set_cell_size(&mut self, cell: (usize, usize)) { if let Some(pane) = &mut self.pane { pane.cell = (cell.0.max(1), cell.1.max(1)); } }

    /// Whether a picture may be on the screen.
    pub fn has_pictures(&self) -> bool { self.pane.as_ref().is_some_and(|pane| !pane.pictures.is_empty()) }

    /// Let the pictures go that are on no screen any more.
    pub fn forget_pictures(&mut self) {
        let Some(pane) = self.pane.as_mut().filter(|pane| !pane.pictures.is_empty()) else { return };
        let cells = self.main_screen.iter().flat_map(|main| main.cells.iter()).chain(self.cells.iter());
        let seen: alloc::collections::BTreeSet<u32> = cells.filter(|cell| cell.more != 0).map(|cell| pane.rare(cell).picture).collect();
        pane.pictures.retain(|(number, _)| seen.contains(number));
        pane.picture_bytes = pane.pictures.iter().map(|(_, picture)| picture.bytes()).sum();
        pane.pictures_due = (2 * pane.pictures.len()).max(FEW_PICTURES);
    }

    /// The rows of pictures that are whole. One that something was written over, or that was cut, is not among them.
    pub fn strips(&self) -> Vec<Strip<'_>> {
        let Some(pane) = self.pane.as_ref().filter(|pane| !pane.pictures.is_empty()) else { return Vec::new() };
        let mut all = Vec::new();
        for (y, row) in self.cells.chunks_exact(self.cols).enumerate() {
            let mut x = 0;
            for run in row.chunk_by(|a, b| a.more == b.more) {
                let rare = pane.rare(&run[0]);
                // The numbers only grow.
                let picture = pane.pictures.binary_search_by_key(&rare.picture, |(number, _)| *number).ok().map(|at| &pane.pictures[at].1);
                if let Some(picture) = picture.filter(|picture| picture.cells.0 == run.len()) {
                    all.push(Strip { number: rare.picture, picture, piece: rare.piece.into(), x, y, w: run.len() });
                }
                x += run.len();
            }
        }
        all
    }

    /// Put a picture where the cursor is, row by row, as text would come. The cursor goes to the row after it.
    fn put_picture(&mut self, string: &[u8]) {
        let Some(cell) = self.pane.as_ref().map(|pane| pane.cell) else { return };
        let Some(picture) = Picture::new(string, (self.cols.saturating_sub(self.cursor_x), self.rows.saturating_sub(1)), cell) else { return };
        let bytes = picture.bytes();
        if self.pane.as_ref().is_some_and(|pane| pane.pictures.len() >= pane.pictures_due || pane.picture_bytes + bytes > PICTURES) { self.forget_pictures(); }
        let Some(pane) = &mut self.pane else { return };
        pane.picture_count = pane.picture_count.wrapping_add(1).max(1);
        let (number, (w, rows)) = (pane.picture_count, picture.cells);
        pane.picture_bytes += bytes;
        if pane.picture_bytes > PICTURES {
            let mut left = pane.picture_bytes;
            let old = pane.pictures.iter().take_while(|(_, picture)| { let goes = left > PICTURES / 4 * 3; if goes { left -= picture.bytes(); } goes }).count();
            pane.pictures.drain(..old);
            pane.picture_bytes = left;
        }
        pane.pictures.push((number, Arc::new(picture)));
        let x = self.cursor_x;
        for piece in 0..rows {
            let more = self.rare_place(Rare { picture: number, piece: piece as u16, ..Rare::default() }, &mut []);
            let row = self.cursor_y * self.cols;
            self.cut_wide(row + x);
            self.cut_wide(row + x + w);
            self.cells[row + x..row + x + w].fill(Cell { more, ..erased(Ink::Default) });
            self.index(false);
        }
        self.cursor_x = self.first_column();
    }

    /// Take the links from all text on the screens, and forget where they lead.
    pub fn forget_links(&mut self) {
        let Some(pane) = &mut self.pane else { return };
        // What the owner keeps can have the old numbers.
        pane.links_gone = pane.links_gone.saturating_add(pane.links.len() as u32);
        (pane.links, pane.link_bytes, pane.link_places) = (VecDeque::new(), 0, BTreeMap::new());
        for rare in &mut pane.rares { rare.link = 0; }
        // Two that differed in their link alone keep their places.
        pane.places = pane.rares.iter().enumerate().rev().map(|(place, &rare)| (rare, place as u16)).collect();
        self.pen.rare.link = 0;
        self.settle_pen();
    }

    /// OSC 8: `parameters;address`.
    pub(super) fn set_link(&mut self, string: &[u8]) {
        let Some(pane) = &mut self.pane else { return };
        let Some(at) = string.iter().position(|&b| b == b';') else { return };
        let (parameters, address) = (&string[..at], &string[at + 1..]);
        let name = parameters.split(|&b| b == b':').find_map(|part| part.strip_prefix(b"id=")).unwrap_or_default();
        self.pen.rare.link = if address.is_empty() { 0 } else {
            let key = (name.to_vec(), address.to_vec());
            match pane.link_places.get(&key) {
                Some(&place) => place,
                None => pane.new_link(key),
            }
        };
        self.settle_pen();
    }

    /// The control sequences that a multiplexer answers in its own way, or that its terminal lacks.
    /// Whether this is one.
    pub(super) fn control_pane(&mut self, last: u8, sequence: &ControlSequence) -> bool {
        let parameters = sequence.parameters();
        match (sequence.private, sequence.intermediate, last) {
            (b'>', 0, b'c') if parameters == [0] => self.reply("\x1b[>84;0;0c"),
            (b'>', 0, b'q') if parameters == [0] => self.reply("\x1bP>|tmux 3.5a\x1b\\"),
            // XTMODKEYS for "modify other keys", and its end.
            (b'>', 0, b'm' | b'n') => {
                let mode = match parameters { [4, mode, ..] if last == b'm' => (*mode).min(2) as u8, [4 | 0] => 0, _ => return true };
                if let Some(pane) = &mut self.pane { pane.key_mode = mode; }
            }
            // DECRQM.
            (_, b'$', b'p') => {}
            // XTSMGRAPHICS: how many registers of color there are, and how big a picture can be.
            (b'?', 0, b'S') => match parameters {
                [1, 1 | 4, ..] => self.reply("\x1b[?1;0;1024S"),
                [2, 1 | 4, ..] => self.reply(&format!("\x1b[?2;0;{};{}S", self.cols * self.cell_size().0, self.rows * self.cell_size().1)),
                [item @ (1 | 2), ..] => self.reply(&format!("\x1b[?{item};3;0S")),
                _ => {}
            },
            (0, 0, b't') => {
                let (rows, cols) = (self.rows, self.cols);
                let (w, h) = self.cell_size();
                match parameters {
                    [size @ (14 | 15)] => self.reply(&format!("\x1b[{};{};{}t", size - 10, rows * h, cols * w)),
                    [16] => self.reply(&format!("\x1b[6;{h};{w}t")),
                    [19] => self.reply(&format!("\x1b[9;{rows};{cols}t")),
                    [23, ..] => {
                        if let Some(title) = self.titles.pop() {
                            self.notify(Notice::Title(title.clone().into_bytes()));
                            self.title = title;
                        }
                    }
                    _ => return false,
                }
            }
            _ => return false,
        }
        true
    }

    /// The control strings that are a multiplexer's to carry out. Whether this is one.
    pub(super) fn end_pane_string(&mut self, first: u8, string: &[u8], end: &str) -> bool {
        match (first, string) {
            (b'k', name) => self.notify(Notice::Name(name.to_vec())),
            (b'P', outside) => {
                if let Some(outside) = outside.strip_prefix(b"tmux;") { self.notify(Notice::Outside(outside.to_vec())); } else { self.put_picture(outside); }
            }
            (b']', [b'0' | b'2', b';', title @ ..]) => {
                self.title = String::from_utf8_lossy(title).into_owned();
                self.notify(Notice::Title(title.to_vec()));
            }
            (b']', [b'7', b';', path @ ..]) => self.notify(Notice::Path(path.to_vec())),
            (b']', [b'8', b';', link @ ..]) => self.set_link(link),
            (b']', [b'5', b'2', b';', text @ ..]) => {
                let at = text.iter().position(|&b| b == b';');
                if let Some(at) = at { self.notify(Notice::Clipboard(text[at + 1..].to_vec(), text[..at].to_vec(), end == "\x07")); }
            }
            (b']', [b'1', which @ (b'0' | b'1'), b';', color @ ..]) => {
                let which = usize::from(which - b'0');
                let Some(pane) = &mut self.pane else { return true };
                if color != b"?" {
                    match parse_color(color) {
                        Some(color) => pane.colors[which] = Some(color),
                        None => pane.notices.push(Notice::ColorName(10 + which as u8, color.to_vec())),
                    }
                } else if let Some(color) = pane.colors[which].or(pane.outside[which]) {
                    self.reply_color(if which == 0 { "10" } else { "11" }, color, end);
                }
            }
            (b']', [b'1', b'1', which @ (b'0' | b'1')]) => {
                if let Some(pane) = &mut self.pane { pane.colors[usize::from(which - b'0')] = None; }
            }
            (b']', b"12;?") => {
                if let Some(color) = self.cursor_color { self.reply_color("12", color, end); }
            }
            (b']', [b'1', b'2', b';', color @ ..]) => match parse_color(color) {
                Some(color) => self.cursor_color = Some(color),
                None => self.notify(Notice::ColorName(12, color.to_vec())),
            },
            (b']', [b'4', b';', .., b'?']) => {}
            _ => return false,
        }
        true
    }

    /// Put the screen in the history before it is cleared, up to its last row with text.
    pub(super) fn keep_cleared(&mut self) {
        if self.alternate { return; }
        let Some(pane) = self.pane.as_mut().filter(|pane| pane.keeps_cleared) else { return };
        let last = self.cells.chunks_exact(self.cols).rposition(|row| !used(row).is_empty());
        // Screen keeps the empty rows at the end too.
        let count = if pane.is_screen { self.rows } else { last.map_or(0, |last| last + 1) };
        for row in self.cells.chunks_exact(self.cols).take(count) {
            pane.left.push(used(row));
        }
    }

    /// Put a mark on the character of a cell. A character has two at most.
    /// The next character of a pane, which may belong to the one before the cursor.
    pub(super) fn put_pane_char(&mut self, ch: char) {
        // The controls of ISO 6429's second set, which UTF-8 text has no use for.
        if matches!(ch, '\u{80}'..='\u{9f}') { return; }
        if !self.add_pane_mark(ch) && (bu_locale::wcwidth(ch) != 0 || ch == '\u{ad}') { self.put_graphic(ch, None); }
    }

    fn add_pane_mark(&mut self, ch: char) -> bool {
        let Some(pane) = &self.pane else { return false };
        let row = self.cursor_y * self.cols;
        let Some(mut at) = (self.cursor_x + usize::from(self.pending_wrap)).checked_sub(1) else { return false };
        let widened = |cell: &Cell| cell.is_wide() || is_regional(cell.ch) || cell.flags & MARKED != 0 && widens(&pane.rare(cell).marks);
        let is_half = at > 0 && self.wide_cells && self.cells[row + at].ch == ' ' && widened(&self.cells[row + at - 1]);
        if is_half { at -= 1; }
        let cell = self.cells[row + at];
        let mut rare = pane.rare(&cell);
        let count = rare.marks.iter().position(|&mark| mark == '\0').unwrap_or(MARKS);
        let last = if count == 0 { cell.ch } else { rare.marks[count - 1] };
        if ch == '\u{ad}' || !joins(cell.ch, last, ch) { return false; }
        let bytes: usize = cell.ch.len_utf8() + rare.marks[..count].iter().map(|mark| mark.len_utf8()).sum::<usize>();
        if count == MARKS || bytes + ch.len_utf8() > MOST_BYTES { return false; }
        rare.marks[count] = ch;
        self.cells[row + at].more = self.rare_place(rare, &mut []);
        self.cells[row + at].flags |= MARKED;
        // The other half comes to it, if the row has a place for that.
        if !is_half && self.wide_cells && widens(&rare.marks) && !self.pending_wrap {
            self.cells[row + at + 1] = self.space();
            self.advance_to(self.cursor_x + 1);
        }
        true
    }
}
