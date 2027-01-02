//! Copy mode: a look back at what a window wrote, with movements, searches, and marks.
use crate::{
    format,
    model::{Context, Id, Over, Session, Window},
    prompt::Ask,
};
use bu_mux::{
    cell::{self, Glyph, Look},
    history,
};

/// A place in the text of a window: a column, and a line from the oldest one on.
type Spot = (usize, usize);

/// Letters of the usual binding for the keys that the table for copy mode has.
const fn usual(key: u8) -> u8 {
    match key {
        0x81 => b'g',
        0x85 => b'$',
        0x90 => b'k',
        0x8e => b'j',
        0x86 => b'l',
        0x82 => b'h',
        key => key,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Find {
    To(char),
    Till(char),
}

/// A search that goes on with each key: the text, and what there was before each of its characters.
struct Growing {
    text: String,
    back: bool,
    failed: bool,
    before: Vec<(Spot, isize, bool)>,
}

pub struct Copy {
    at: Spot,
    /// The line in the first row. Before the oldest line there are empty rows.
    top: isize,
    mark: Option<Spot>,
    count: Option<usize>,
    appends: bool,
    writes: bool,
    left: Option<usize>,
    right: Option<usize>,
    joins: usize,
    numbers: bool,
    find: Option<(Find, bool)>,
    /// The next key is a character for one of `f`, `F`, `t`, and `T`.
    waits: Option<u8>,
    growing: Option<Growing>,
    /// What the last of them looked for.
    grown: String,
    note: Option<String>,
    w: usize,
    h: usize,
}

/// What a key does besides moving.
enum Then {
    Stay,
    Look,
    Leave(&'static str),
    Copy,
    Tell(String),
    Ask(bool),
}

fn line_count(window: &Window) -> usize {
    window.history.lines.len() + window.vt.size().1
}

/// The glyphs of a line, up to the last one that was written, and whether the text goes on in the next line.
fn line_of(window: &Window, line: usize) -> (Vec<Glyph>, bool) {
    if let Some(line) = window.history.lines.get(line) {
        return (line.glyphs(), line.is_wrapped());
    }
    let row = line - window.history.lines.len();
    if row >= window.vt.size().1 {
        return (Vec::new(), false);
    }
    let cells = window.vt.row(row);
    (
        history::text_of(&window.vt, cells),
        history::continues(&window.vt, cells),
    )
}

/// The characters of a line by columns. The second half of a wide one is empty.
fn chars(window: &Window, line: usize) -> Vec<char> {
    line_of(window, line)
        .0
        .iter()
        .map(|glyph| if glyph.width == 0 { '\0' } else { glyph.ch })
        .collect()
}

fn end_of(text: &[char]) -> usize {
    text.iter().rposition(|c| *c != ' ').unwrap_or(0)
}

/// 0 for blanks, and for words of one kind the same number.
fn class(c: Option<&char>, big: bool) -> u8 {
    match c {
        None | Some(' ') => 0,
        Some(_) if big => 1,
        Some(c)
            if c.is_alphanumeric()
                || matches!(c, '.' | '-' | ':' | '@' | '%' | '+' | '_' | '\0') =>
        {
            1
        }
        Some(_) => 2,
    }
}

impl Copy {
    pub fn new(window: &Window, w: usize, h: usize, top: usize) -> Self {
        let (x, y) = window.vt.cursor();
        let kept = window.history.lines.len();
        Self {
            at: (x, kept + y),
            top: (kept + top) as isize,
            mark: None,
            count: None,
            appends: false,
            writes: false,
            left: None,
            right: None,
            joins: 0,
            numbers: false,
            find: None,
            waits: None,
            growing: None,
            grown: String::new(),
            note: None,
            w,
            h,
        }
    }

    /// The window or its region has another size. The answer is whether it is the same one.
    pub fn fit(&mut self, window: &Window, h: usize) -> bool {
        let (w, rows) = window.vt.size();
        let before = (self.w, self.h);
        (self.w, self.h) = (w.max(1), h.min(rows).max(1));
        self.at = (
            self.at.0.min(self.w - 1),
            self.at.1.min(line_count(window).saturating_sub(1)),
        );
        self.follow(window, false);
        before == (self.w, self.h)
    }

    /// Where the mouse pointed to.
    pub fn point(&mut self, x: usize, y: usize) {
        self.at = (x, (self.top + y as isize).max(0) as usize);
    }

    fn row(&self) -> isize {
        self.at.1 as isize - self.top
    }

    /// The highest that the view goes: lines that were never written are empty rows before the oldest one.
    fn floor(window: &Window) -> isize {
        -(window
            .history
            .limit
            .saturating_sub(window.history.lines.len()) as isize)
    }

    /// Show the oldest line in the middle, as far as that goes.
    fn show_oldest(&mut self, window: &Window) {
        self.at.1 = 0;
        self.top = (-(self.h as isize - 1) / 2).max(Self::floor(window));
    }

    /// Bring the line with the cursor into view: as little as possible, or to the middle.
    fn follow(&mut self, window: &Window, middle: bool) {
        let (line, h) = (self.at.1 as isize, self.h as isize);
        if middle && !(self.top..self.top + h).contains(&line) {
            self.top = line - (h - 1) / 2;
        }
        self.top = self.top.min(line).max(line + 1 - h);
        self.top = self
            .top
            .min(line_count(window) as isize - h)
            .max(Self::floor(window));
    }

    fn margin(&self) -> usize {
        self.left.unwrap_or(0).max(if self.numbers { 8 } else { 0 })
    }

    /// The rows of the view, and where the cursor is.
    pub fn draw(&self, window: &Window, w: usize, h: usize) -> (Vec<Vec<Glyph>>, (usize, usize)) {
        let mut rows: Vec<Vec<Glyph>> = Vec::with_capacity(h);
        let marked = self.mark.map(|mark| {
            if (mark.1, mark.0) <= (self.at.1, self.at.0) {
                (mark, self.at)
            } else {
                (self.at, mark)
            }
        });
        for y in 0..h as isize {
            let Ok(line) = usize::try_from(self.top + y) else {
                rows.push(Vec::new());
                continue;
            };
            let mut glyphs = line_of(window, line).0;
            if let Some((from, to)) = marked.filter(|(from, to)| (from.1..=to.1).contains(&line)) {
                let begin = if line == from.1 { from.0 } else { 0 }.max(self.left.unwrap_or(0));
                let end = if line == to.1 { to.0 + 1 } else { glyphs.len() }
                    .min(self.right.map_or(usize::MAX, |right| right + 1));
                // What is behind the last character of a line is no text.
                let end = end.min(
                    glyphs
                        .iter()
                        .rposition(|glyph| glyph.ch != ' ')
                        .map_or(0, |at| at + 1),
                );
                for glyph in glyphs.iter_mut().take(end).skip(begin) {
                    glyph.look.attrs ^= cell::REVERSE;
                }
            }
            rows.push(glyphs);
        }
        if let (Some(note), Some(last)) = (&self.note, rows.last_mut()) {
            let mut note = format::glyphs(note, format::STANDOUT);
            note.extend([Glyph::space(Look::default()); 2]);
            if last.len() > note.len() {
                note.extend_from_slice(&last[note.len()..]);
            }
            *last = note;
        }
        (
            rows,
            (
                self.at.0.min(w.saturating_sub(1)),
                (self.row().max(0) as usize).min(h.saturating_sub(1)),
            ),
        )
    }

    /// Go to a word: its beginning or its end, forward or back. Forward there has to be one.
    fn word(&mut self, window: &Window, key: u8) -> bool {
        let (lines, big) = (line_count(window), key.is_ascii_uppercase());
        let (mut x, mut line) = self.at;
        let mut text = chars(window, line);
        let is = |text: &[char], x: usize| class(text.get(x), big);
        match key.to_ascii_lowercase() {
            b'w' => {
                let own = is(&text, x);
                while own != 0 && is(&text, x) == own {
                    x += 1;
                }
                let last = (x.min(self.w - 1), line);
                loop {
                    while x < text.len() && is(&text, x) == 0 {
                        x += 1;
                    }
                    if x < text.len() {
                        break;
                    }
                    if line + 1 >= lines {
                        self.at = last;
                        return false;
                    }
                    (line, x) = (line + 1, 0);
                    text = chars(window, line);
                }
            }
            b'e' => {
                x += 1;
                loop {
                    while x < text.len() && is(&text, x) == 0 {
                        x += 1;
                    }
                    if x < text.len() {
                        break;
                    }
                    if line + 1 >= lines {
                        return false;
                    }
                    (line, x) = (line + 1, 0);
                    text = chars(window, line);
                }
                let own = is(&text, x);
                while x + 1 < text.len() && is(&text, x + 1) == own {
                    x += 1;
                }
            }
            _ => {
                loop {
                    while x > 0 && is(&text, x - 1) == 0 {
                        x -= 1;
                    }
                    if x > 0 || line == 0 {
                        break;
                    }
                    line -= 1;
                    text = chars(window, line);
                    x = text.len();
                }
                let own = if x > 0 { is(&text, x - 1) } else { 0 };
                while x > 0 && is(&text, x - 1) == own {
                    x -= 1;
                }
            }
        }
        self.at = (x.min(self.w - 1), line);
        true
    }

    /// The next place where a text is, after or before the cursor.
    fn search(
        &self,
        window: &Window,
        wanted: &str,
        back: bool,
        here: bool,
        ignore: bool,
    ) -> Option<Spot> {
        let fold = |c: char| {
            if ignore {
                c.to_lowercase().next().unwrap_or(c)
            } else {
                c
            }
        };
        let wanted: Vec<char> = wanted.chars().map(fold).collect();
        if wanted.is_empty() {
            return None;
        }
        let find = |line: usize, range: std::ops::Range<usize>| -> Option<usize> {
            let text: Vec<(usize, char)> = chars(window, line)
                .into_iter()
                .enumerate()
                .filter(|(_, c)| *c != '\0')
                .map(|(at, c)| (at, fold(c)))
                .collect();
            let mut found = text
                .windows(wanted.len())
                .filter(|part| {
                    range.contains(&part[0].0) && part.iter().map(|(_, c)| c).eq(&wanted)
                })
                .map(|part| part[0].0);
            if back {
                found.last()
            } else {
                found.next()
            }
        };
        let (x, line) = self.at;
        if back {
            return find(line, 0..x + usize::from(here))
                .map(|x| (x, line))
                .or_else(|| {
                    (0..line)
                        .rev()
                        .find_map(|line| find(line, 0..usize::MAX).map(|x| (x, line)))
                });
        }
        find(line, x + usize::from(!here)..usize::MAX)
            .map(|x| (x, line))
            .or_else(|| {
                (line + 1..line_count(window))
                    .find_map(|line| find(line, 0..usize::MAX).map(|x| (x, line)))
            })
    }

    /// A key while a search grows. The answer is whether it was one for it.
    fn grow(&mut self, window: &Window, key: &str, ignore: bool) {
        let Some(mut growing) = self.growing.take() else {
            return;
        };
        let first = key.chars().next().unwrap_or('\0');
        let mut here = true;
        match first {
            '\x13' | '\x12' => {
                here = false;
                growing.back = first == '\x12';
                if growing.text.is_empty() {
                    growing.text.clone_from(&self.grown);
                }
            }
            '\x08' | '\x7f' => {
                growing.text.pop();
                if let Some((at, top, failed)) = growing.before.pop() {
                    (self.at, self.top, growing.failed) = (at, top, failed);
                }
                self.show_growth(growing);
                return;
            }
            '\x07' => {
                self.note = None;
                return;
            }
            '\x1b' => {
                self.grown.clone_from(&growing.text);
                self.note = None;
                return;
            }
            first if first.is_control() => {
                self.show_growth(growing);
                return;
            }
            _ => {
                growing.before.push((self.at, self.top, growing.failed));
                growing.text.push_str(key);
            }
        }
        if !growing.text.is_empty() {
            match self.search(window, &growing.text, growing.back, here, ignore) {
                Some(at) => {
                    self.at = at;
                    growing.failed = false;
                    self.follow(window, false);
                    self.top = self.top.max(at.1 as isize + 2 - self.h as isize);
                }
                None => growing.failed = true,
            }
        }
        self.grown.clone_from(&growing.text);
        self.show_growth(growing);
    }

    fn show_growth(&mut self, growing: Growing) {
        self.note = Some(format!(
            "{}I-search{}: {}",
            if growing.failed { "failing " } else { "" },
            if growing.back { " backward" } else { "" },
            growing.text
        ));
        self.growing = Some(growing);
    }

    fn jump(&mut self, window: &Window, find: Find, back: bool, count: usize) {
        let text = chars(window, self.at.1);
        let (Find::To(wanted) | Find::Till(wanted)) = find;
        let mut x = self.at.0;
        let till = matches!(find, Find::Till(_));
        for turn in 0..count {
            // The character right beside the cursor is where the last jump ended.
            let skip = usize::from(till && turn == 0) + 1;
            let next = if back {
                text.get(..(x + 1).saturating_sub(skip))
                    .and_then(|text| text.iter().rposition(|c| *c == wanted))
            } else {
                text.iter()
                    .enumerate()
                    .skip(x + skip)
                    .find(|(_, c)| **c == wanted)
                    .map(|(at, _)| at)
            };
            match next {
                Some(next) => x = next,
                None => return,
            }
        }
        self.at.0 = match (till, back) {
            (true, true) => x + 1,
            (true, false) => x - 1,
            _ => x,
        };
    }

    /// The first character of a line that is no blank.
    fn first_of(&self, window: &Window, line: usize) -> Spot {
        (
            chars(window, line)
                .iter()
                .position(|c| *c != ' ')
                .unwrap_or(0)
                .max(self.left.unwrap_or(0)),
            line,
        )
    }

    fn mark_here(&mut self) -> Then {
        self.mark = Some(self.at);
        Then::Tell(format!(
            "First mark set - Column {} Line {}",
            self.at.0 + 1,
            self.row() + 1
        ))
    }

    fn key(&mut self, window: &Window, key: u8, wanted: &str, crlf: bool) -> Then {
        self.note = None;
        let lines = line_count(window);
        // A blank is no character to look for: it does what it usually does.
        if let Some(kind) = self.waits.take().filter(|_| (b'!'..0x80).contains(&key)) {
            let c = char::from(key);
            let find = if kind.eq_ignore_ascii_case(&b'f') {
                Find::To(c)
            } else {
                Find::Till(c)
            };
            self.find = Some((find, kind.is_ascii_uppercase()));
            let count = self.count.take().unwrap_or(1);
            self.jump(window, find, kind.is_ascii_uppercase(), count);
            return Then::Stay;
        }
        if key.is_ascii_digit() && (key != b'0' || self.count.is_some()) {
            self.count =
                Some((self.count.unwrap_or(0) * 10 + usize::from(key - b'0')).min(1 << 24));
            return Then::Stay;
        }
        let given = self.count.take();
        let count = given.unwrap_or(1).max(1);
        let (margin, h) = (self.margin(), self.h);
        let mut middle = false;
        match usual(key) {
            b'h' | 8 | 127 => self.at.0 = self.at.0.saturating_sub(count),
            b'l' => self.at.0 = (self.at.0 + count).min(self.w - 1),
            b'j' | 14 => self.at.1 = (self.at.1 + count).min(lines - 1),
            b'k' | 16 => self.at.1 = self.at.1.saturating_sub(count),
            b'+' => self.at = self.first_of(window, (self.at.1 + count).min(lines - 1)),
            b'-' => self.at = self.first_of(window, self.at.1.saturating_sub(count)),
            b'0' | 1 => self.at.0 = margin,
            b'^' => self.at = self.first_of(window, self.at.1),
            b'$' => self.at.0 = end_of(&chars(window, self.at.1)),
            b'|' => self.at.0 = (count - 1).min(self.w - 1),
            b'H' => self.at = (margin, self.top.max(0) as usize),
            b'M' => self.at = (margin, (self.top + (h as isize - 1) / 2).max(0) as usize),
            b'L' => self.at = (margin, (self.top + h as isize - 1).max(0) as usize),
            b'g' | b'G' => {
                let line = if key == b'g' { Some(1) } else { given }
                    .map_or(lines as isize - 1, |line| {
                        line as isize - 1 + Self::floor(window)
                    });
                self.at = (margin, line.clamp(0, lines as isize - 1) as usize);
                if line < 0 {
                    self.show_oldest(window);
                }
                middle = true;
            }
            b'%' => {
                self.at = (margin, (lines * count.min(100) / 100).min(lines - 1));
                middle = true;
            }
            key @ (b'w' | b'b' | b'e' | b'B' | b'E') => {
                for _ in 0..count {
                    if !self.word(window, key) {
                        break;
                    }
                }
            }
            b'f' | b'F' | b't' | b'T' => {
                self.waits = Some(key);
                self.count = given;
            }
            key @ (b';' | b',') => {
                if let Some((find, back)) = self.find {
                    self.jump(window, find, back != (key == b','), count);
                }
            }
            5 => {
                self.top = (self.top + count as isize).min(lines as isize - h as isize);
                self.at.1 = self.at.1.max(self.top.max(0) as usize);
            }
            25 => {
                self.top = (self.top - count as isize).max(Self::floor(window));
                self.at.1 = self.at.1.min((self.top + h as isize - 1).max(0) as usize);
            }
            key @ (21 | 4) => {
                let by = given.unwrap_or(h.div_ceil(2));
                let before = self.at.1;
                self.at.1 = if key == 21 {
                    before.saturating_sub(by)
                } else {
                    (before + by).min(lines - 1)
                };
                // The cursor keeps its row. Below the last line there are no empty ones.
                self.top = (self.top + self.at.1 as isize - before as isize)
                    .min(lines as isize - h as isize);
            }
            2 => self.at.1 = self.at.1.saturating_sub(count * h),
            6 => self.at.1 = (self.at.1 + count * h).min(lines - 1),
            b'/' | b'?' => return Then::Ask(key == b'?'),
            19 | 18 => {
                self.show_growth(Growing {
                    text: String::new(),
                    back: key == 18,
                    failed: false,
                    before: Vec::new(),
                });
                return Then::Look;
            }
            7 => {
                // The first row, counted as if the scrollback were full.
                let above = (window.history.limit
                    - window.history.lines.len().min(window.history.limit))
                .saturating_add_signed(self.top);
                return Then::Tell(format!(
                    "Column {} Line {}(+{above})",
                    self.at.0 + 1,
                    self.row() + 1
                ));
            }
            b'x' | b'o' => {
                if let Some(mark) = self.mark {
                    (self.mark, self.at) = (Some(self.at), mark);
                }
            }
            b'a' => {
                self.appends = !self.appends;
                return Then::Tell(
                    if self.appends {
                        ":set append"
                    } else {
                        ":set noappend"
                    }
                    .to_owned(),
                );
            }
            b'A' => {
                self.appends = true;
                return if self.mark.is_some() {
                    Then::Copy
                } else {
                    self.mark_here()
                };
            }
            b'>' => {
                self.writes = true;
                return if self.mark.is_some() {
                    Then::Copy
                } else {
                    self.mark_here()
                };
            }
            b' ' | b'\r' | b'\n' => {
                return if self.mark.is_some() {
                    Then::Copy
                } else {
                    self.mark_here()
                }
            }
            b'Y' => {
                let first = self.at.1;
                self.mark = Some((margin, first));
                let last = (first + count - 1).min(lines - 1);
                self.at = (end_of(&chars(window, last)), last);
                return Then::Copy;
            }
            b'y' => {
                // The second one ends what the first began.
                if self.mark.is_none() {
                    self.mark = Some((margin, self.at.1));
                }
                self.at.0 = if self.mark.is_some_and(|mark| mark.1 > self.at.1) {
                    margin
                } else {
                    end_of(&chars(window, self.at.1))
                };
            }
            b'W' => {
                let text = chars(window, self.at.1);
                let mut x = self.at.0;
                if class(text.get(x), false) == 0 {
                    // Behind the last word it is that one.
                    if !self.word(window, b'w') {
                        if self.mark.is_some() {
                            return Then::Copy;
                        }
                        self.word(window, b'b');
                    }
                    x = self.at.0;
                }
                let text = chars(window, self.at.1);
                let own = class(text.get(x), false);
                while x > 0 && class(text.get(x - 1), false) == own {
                    x -= 1;
                }
                self.mark = self.mark.or(Some((x, self.at.1)));
                while own != 0 && class(text.get(x + 1), false) == own {
                    x += 1;
                }
                self.at.0 = x;
                for _ in 1..count {
                    self.word(window, b'e');
                }
                return Then::Copy;
            }
            b'c' => self.left = Some(given.map_or(self.at.0, |column| column.saturating_sub(1))),
            b'C' => self.right = Some(given.map_or(self.at.0, |column| column.saturating_sub(1))),
            b'J' => {
                self.joins = (self.joins + 1) % 4;
                return Then::Tell(
                    [
                        if crlf {
                            "Multiple lines (CR/LF)"
                        } else {
                            "Multiple lines (LF)"
                        },
                        "Lines joined",
                        "Lines joined with blanks",
                        "Lines joined with comma",
                    ][self.joins]
                        .to_owned(),
                );
            }
            b'v' | b'V' => {
                self.numbers = !self.numbers;
                self.left = self.numbers.then_some(8);
                return Then::Tell(if self.numbers { ":set nu" } else { ":set nonu" }.to_owned());
            }
            key @ (b'n' | b'N') => {
                return Then::Tell(
                    if wanted.is_empty() {
                        "No previous pattern"
                    } else if key == b'n' {
                        "n"
                    } else {
                        "N"
                    }
                    .to_owned(),
                )
            }
            12 | b'@' | 0 => {}
            _ => return Then::Leave("Copy mode aborted"),
        }
        self.follow(window, middle);
        Then::Stay
    }

    /// The text between the marks.
    fn taken(&self, window: &Window, crlf: bool) -> String {
        let Some(mark) = self.mark else {
            return String::new();
        };
        let ((x1, first), (x2, last)) = if (mark.1, mark.0) <= (self.at.1, self.at.0) {
            (mark, self.at)
        } else {
            (self.at, mark)
        };
        let separator = [if crlf { "\r\n" } else { "\n" }, "", " ", ","][self.joins];
        let mut out = String::new();
        for line in first..=last.min(line_count(window) - 1) {
            let (glyphs, wrapped) = line_of(window, line);
            let begin = if line == first { x1 } else { 0 }.max(self.left.unwrap_or(0));
            let end = if line == last { x2 + 1 } else { usize::MAX }
                .min(self.right.map_or(usize::MAX, |right| right + 1));
            let whole = end >= glyphs.len();
            let mut text = String::new();
            for glyph in glyphs.iter().take(end).skip(begin) {
                glyph.push_to(&mut text);
            }
            let goes_on = wrapped && whole;
            // Blanks at the end of a line are not text.
            if !goes_on && line != last && glyphs.iter().skip(end).all(|glyph| glyph.ch == ' ') {
                text.truncate(text.trim_end_matches(' ').len());
            }
            out.push_str(&text);
            if line != last && !goes_on {
                out.push_str(separator);
            }
        }
        out
    }
}

impl Session {
    /// Begin copy mode in the region with the focus.
    pub fn enter_copy(&mut self, id: Id) -> bool {
        let Some(display) = self.displays.get_mut(&id) else {
            return false;
        };
        let region = display.region_mut();
        let (w, h, top) = (region.w, region.h, region.top);
        if !region.over.is_empty() {
            return false;
        }
        let Some(window) = region.window else {
            return false;
        };
        if w < 5 || h < 2 || self.is_hidden(id, window) {
            return false;
        }
        let Some(window) = self.windows.get(&window) else {
            return false;
        };
        let copy = Copy::new(window, window.vt.size().0, h.min(window.vt.size().1), top);
        let (own, (x, y), limit) = (window.id, window.vt.cursor(), window.history.limit);
        let (w, h) = window.vt.size();
        let Some(display) = self.displays.get_mut(&id) else {
            return false;
        };
        display.region_mut().over.push(Over::Copy(Box::new(copy)));
        display.dirty = true;
        self.settle_held(own);
        self.tell(
            id,
            &format!(
                "Copy mode - Column {} Line {}(+{limit}) ({w},{h})",
                x + 1,
                y + 1
            ),
        );
        true
    }

    fn with_copy<T>(&mut self, id: Id, run: impl FnOnce(&mut Copy, &Window) -> T) -> Option<T> {
        let region = self.displays.get_mut(&id)?.region_mut();
        let window = self.windows.get(&region.window?)?;
        let copy = region.over.iter_mut().rev().find_map(|over| match over {
            Over::Copy(copy) => Some(copy),
            _ => None,
        })?;
        Some(run(copy, window))
    }

    /// Whether the user of a display may not see a window, and hears of that.
    fn is_hidden(&mut self, id: Id, window: Id) -> bool {
        let Some((user, own)) = self
            .displays
            .get(&id)
            .map(|display| display.user)
            .zip(self.windows.get(&window))
        else {
            return true;
        };
        if self.may_see(user, own) {
            return false;
        }
        let text = format!(
            "window {}: read permission denied (user {})",
            own.number, self.users[user].name
        );
        self.tell(id, &text);
        true
    }

    /// End copy mode in all windows that the user of a display may not see any longer.
    pub fn leave_hidden_copies(&mut self, id: Id) {
        let Some(display) = self.displays.get(&id) else {
            return;
        };
        let hidden: Vec<Id> = display
            .layout
            .regions
            .values()
            .filter(|region| region.copies())
            .filter_map(|region| region.window)
            .filter(|window| {
                self.windows
                    .get(window)
                    .is_some_and(|window| !self.may_see(display.user, window))
            })
            .collect();
        let Some(display) = self.displays.get_mut(&id) else {
            return;
        };
        for region in display
            .layout
            .regions
            .values_mut()
            .filter(|region| region.window.is_some_and(|window| hidden.contains(&window)))
        {
            region.over.retain(|over| !matches!(over, Over::Copy(_)));
        }
        for window in hidden {
            self.settle_held(window);
        }
    }

    /// End copy mode where a window has another size now: the lines are others.
    pub fn leave_changed(&mut self, id: Id, windows: &[Id]) {
        if windows.is_empty() {
            return;
        }
        let Some(display) = self.displays.get_mut(&id) else {
            return;
        };
        for region in display.layout.regions.values_mut().filter(|region| {
            region
                .window
                .is_some_and(|window| windows.contains(&window))
        }) {
            region.over.retain(|over| !matches!(over, Over::Copy(_)));
        }
        for window in windows {
            self.settle_held(*window);
        }
        self.tell(id, "Aborted because of window size change.");
    }

    fn leave_copy(&mut self, id: Id) {
        let Some(display) = self.displays.get_mut(&id) else {
            return;
        };
        let region = display.region_mut();
        region.over.retain(|over| !matches!(over, Over::Copy(_)));
        let window = region.window;
        // What is told next does not wait.
        (display.dirty, display.message) = (true, None);
        if let Some(window) = window {
            self.settle_held(window);
        }
    }

    pub fn copy_key(&mut self, id: Id, key: u8) {
        let key = self.settings.mark_keys.get(&key).copied().unwrap_or(key);
        let (ignore, crlf, last) = (
            self.settings.ignorecase,
            self.settings.crlf,
            self.settings.wanted.clone(),
        );
        self.dirty(id);
        let then = self.with_copy(id, |copy, window| {
            if copy.growing.is_some() {
                copy.grow(window, char::from(key).encode_utf8(&mut [0; 4]), ignore);
                return Then::Stay;
            }
            copy.key(window, key, &last.0, crlf)
        });
        match then {
            None | Some(Then::Stay) => {}
            Some(Then::Look) => {
                if let Some(display) = self.displays.get_mut(&id) {
                    display.message = None;
                }
            }
            Some(Then::Ask(back)) => {
                self.ask(id, if back { "?" } else { "/" }, Ask::Search(back), "")
            }
            Some(Then::Tell(text)) => match &text[..] {
                "n" => self.search_again(id, last.1),
                "N" => self.search_again(id, !last.1),
                text => self.tell(id, text),
            },
            Some(Then::Leave(text)) => {
                self.leave_copy(id);
                self.tell(id, text);
            }
            Some(Then::Copy) => self.finish_copy(id),
        }
    }

    fn finish_copy(&mut self, id: Id) {
        let crlf = self.settings.crlf;
        let Some((text, appends, writes)) = self.with_copy(id, |copy, window| {
            (copy.taken(window, crlf), copy.appends, copy.writes)
        }) else {
            return;
        };
        let Some(user) = self.displays.get(&id).map(|display| display.user) else {
            return;
        };
        let buffer = &mut self.users[user].buffer;
        let bytes = bu_mux::text::to_bytes(&text);
        let count = bytes.len();
        if appends && count > 0 {
            buffer.extend_from_slice(if crlf { b"\r\n" } else { b"\n" });
        } else if !appends {
            buffer.clear();
        }
        buffer.extend_from_slice(&bytes);
        self.leave_copy(id);
        self.tell(
            id,
            &if appends {
                format!("Appended {count} characters to buffer")
            } else {
                format!("Copied {count} characters into buffer")
            },
        );
        // What was copied is told, and not that it was written.
        if writes && count > 0 {
            let context = Context {
                from: "-X".to_owned(),
                ..self.context_of(id)
            };
            self.run(&context, "writebuf", &[]);
        }
    }

    /// Look for a text in copy mode.
    pub fn search_for(&mut self, id: Id, wanted: &str, back: bool) {
        if !wanted.is_empty() {
            self.settings.wanted.0 = wanted.to_owned();
        }
        self.settings.wanted.1 = back;
        self.search_again(id, back);
    }

    fn search_again(&mut self, id: Id, back: bool) {
        let (wanted, ignore) = (self.settings.wanted.0.clone(), self.settings.ignorecase);
        let found = self.with_copy(id, |copy, window| {
            copy.search(window, &wanted, back, false, ignore)
                .map(|at| {
                    copy.at = at;
                    copy.follow(window, false);
                })
                .is_some()
        });
        if found == Some(false) {
            self.tell(id, "Pattern not found");
        }
    }

    /// Type a command again: the last line before the cursor's that begins like it.
    pub fn recall_command(&mut self, id: Id) -> bool {
        let Some(window) = self.displays.get(&id).and_then(|display| display.window()) else {
            return false;
        };
        // It hears that already.
        if self.is_hidden(id, window) {
            return true;
        }
        let Some(window) = self.windows.get(&window) else {
            return false;
        };
        let (x, y) = window.vt.cursor();
        let own = window.history.lines.len() + y;
        let text = chars(window, own);
        let typed: Vec<char> = (0..x)
            .map(|at| text.get(at).copied().unwrap_or(' '))
            .collect();
        let Some(rest) = (0..own).rev().map(|line| chars(window, line)).find(|line| {
            line.len() > typed.len()
                && line.starts_with(&typed)
                && line[typed.len()..].iter().any(|c| *c != ' ')
        }) else {
            return false;
        };
        let text: String = rest[typed.len()..=end_of(&rest)]
            .iter()
            .filter(|c| **c != '\0')
            .collect();
        let (user, window) = (
            self.displays.get(&id).map_or(0, |display| display.user),
            window.id,
        );
        self.users[user].buffer = bu_mux::text::to_bytes(&text);
        self.paste(window, &bu_mux::text::to_bytes(&text));
        true
    }

    /// The text of a window for a file: what it shows, and all before it if that is wanted.
    pub fn window_text(&self, window: &Window, all: bool) -> String {
        let kept = window.history.lines.len();
        let mut out = String::new();
        for line in if all { 0 } else { kept }..line_count(window) {
            let text = format::plain(&line_of(window, line).0);
            out.push_str(text.trim_end_matches(' '));
            out.push('\n');
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_have_classes() {
        let text: Vec<char> = "a_b,, c".chars().collect();
        assert_eq!(
            (0..8)
                .map(|at| class(text.get(at), false))
                .collect::<Vec<_>>(),
            [1, 1, 1, 2, 2, 0, 1, 0]
        );
        assert_eq!(
            (0..8)
                .map(|at| class(text.get(at), true))
                .collect::<Vec<_>>(),
            [1, 1, 1, 1, 1, 0, 1, 0]
        );
    }
}
