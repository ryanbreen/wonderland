//! How the parts of the screen look: the kinds of words in code, what matches, the bracket
//! that belongs to the one at the cursor, and the columns that stand out. Vim's reference
//! manual, syntax.txt, highlight-groups, and pi_paren.txt.
use crate::edit::Visual;
use crate::motion::{next, prev, Pos};
use bu_lines::colors::{columns, Look, Part};
use bu_lines::settings::pairs;
use bu_lines::Span;

/// A text that looks like a part of the screen, and as nothing after it.
pub(crate) fn dressed(look: Look, text: &[u8]) -> Vec<u8> {
    if look == Look::NONE || text.is_empty() {
        return text.to_vec();
    }
    let mut out = Vec::with_capacity(text.len() + 16);
    look.turn(&mut out);
    out.extend_from_slice(text);
    out.extend_from_slice(b"\x1b[m");
    out
}

/// How a cell looks: what its text is, and what is on top of that and of the columns that
/// stand out.
#[derive(Clone, Copy, Default)]
pub(crate) struct Layers {
    pub text: Look,
    pub over: Look,
    /// That it is selected, which the cell of the cursor does not show.
    pub selected: Look,
    /// How the line looks there, where that is not as the rest of it.
    pub line: Option<Look>,
    /// What is on top of all that.
    pub top: Look,
}

/// The looks of the cells of a line that do not come from its text.
#[derive(Default)]
pub(crate) struct Behind {
    /// The whole line, with cursorline.
    pub line: Option<Look>,
    /// Columns from 0, and how they look.
    pub columns: Vec<(usize, Look)>,
    /// Where the cursor of a selection is.
    pub cursor: Option<usize>,
    /// It is one of columns, which has no ends of lines.
    pub block: bool,
    /// The last column of a block that shows also where no text is: the option virtualedit.
    pub free: Option<usize>,
    pub special: Look,
    pub nothing: Look,
    pub concealed: Look,
}

impl Behind {
    pub fn at(&self, column: usize, own: Layers) -> Look {
        let line = own.line.or(self.line);
        let line = line.map_or(own.text, |line| own.text.under(line));
        let over = match self.cursor == Some(column) {
            true => own.over,
            false => own.over.under(own.selected),
        };
        if self.columns.is_empty() {
            return line.under(over).under(own.top);
        }
        let columns = self.columns.iter().filter(|(at, _)| *at == column);
        columns
            .fold(line, |look, (_, own)| look.under(*own))
            .under(over)
            .under(own.top)
    }
    /// Whether blanks after the text look like something, from a column on.
    pub fn goes_on(&self, column: usize) -> bool {
        self.line.is_some() || self.columns.iter().any(|(at, _)| *at >= column)
    }
}

/// The kind of each byte of a line, asked for from the left to the right.
pub(crate) struct Kinds {
    spans: Vec<Span>,
    at: usize,
}
impl Kinds {
    pub fn at(&mut self, byte: usize) -> u8 {
        self.span(byte).kind
    }
    /// The part of the line that a byte is in.
    pub fn span(&mut self, byte: usize) -> Span {
        while self
            .spans
            .get(self.at)
            .is_some_and(|span| span.to as usize <= byte)
        {
            self.at += 1;
        }
        match self.spans.get(self.at) {
            Some(span) if span.from as usize <= byte => *span,
            _ => Span::default(),
        }
    }
}

/// Where a line has something that stands out, from a byte to another.
pub(crate) type Places = Vec<(usize, usize)>;

/// How many bytes are looked at for the other bracket of a pair.
const FAR: usize = 1_000_000;

/// Comments, texts, and escapes, whose brackets belong to no code.
fn is_text(kind: u8) -> bool {
    b"CSHXhm!".contains(&kind) || kind == 138
}

/// A part of a line that is concealed: Vim's reference manual, conceal.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Concealed {
    pub from: usize,
    pub to: usize,
    /// Which one it is: one character can stand for all of it.
    pub number: usize,
    pub sign: Option<char>,
}

impl Visual {
    pub(crate) fn look_of(&self, part: Part) -> Look {
        self.editor.colors.part(part)
    }

    /// What the words of a line are.
    pub(crate) fn kinds(&self, row: usize) -> Kinds {
        let most = self.editor.num("synmaxcol");
        let mut spans = match self.editor.colored() {
            Some(name) => self.editor.buffer.kinds(name, row, most),
            None => Vec::new(),
        };
        for span in spans.iter_mut().filter(|span| span.group > 0) {
            // As what its brackets count.
            self.editor.colors.span(span);
        }
        Kinds { spans, at: 0 }
    }

    /// The parts of a line that are concealed now, in order. In the line of the cursor and in
    /// what is selected that depends on the mode: Vim's reference manual, concealcursor.
    pub(crate) fn concealed(&self, row: usize, here: Pos, current: bool) -> Vec<Concealed> {
        let level = self.editor.num("conceallevel");
        if level == 0 {
            return Vec::new();
        }
        let mode = match self.anchor {
            _ if self.typing_search() => b'c',
            _ if self.inserting => b'i',
            Some(_) => b'v',
            None => b'n',
        };
        let near = match self.anchor.filter(|_| mode == b'v') {
            Some((anchor, _)) => {
                (anchor.min(self.pos).row..=anchor.max(self.pos).row).contains(&row)
            }
            None => row == here.row,
        };
        if current && near && !self.editor.value("concealcursor").contains(&mode) {
            return Vec::new();
        }
        let usual = match level {
            1 => Some(self.list_chars().conceal.unwrap_or(' ')),
            _ => None,
        };
        let sign = |own: Option<char>| own.or(usual).filter(|_| level < 3);
        let mut found = Vec::new();
        for span in self.kinds(row).spans {
            if span.hide > 0 {
                found.push(Concealed {
                    from: span.from as usize,
                    to: span.to as usize,
                    number: span.hide as usize,
                    sign: sign(char::from_u32(span.sign).filter(|sign| *sign != '\0')),
                });
            }
        }
        for mark in self.editor.matches.iter() {
            if !mark.group.eq_ignore_ascii_case(b"Conceal") {
                continue;
            }
            let places = match &mark.re {
                Some(re) => self.places_of(re, &[row], |_| true),
                None => self.places_given(&mark.places, &[row]),
            };
            for (from, to) in places.into_iter().flatten() {
                found.retain(|own: &Concealed| own.to <= from || to <= own.from);
                found.push(Concealed {
                    from,
                    to,
                    number: usize::MAX - from,
                    sign: sign(mark.conceal),
                });
            }
        }
        found.sort_by_key(|own| own.from);
        found
    }

    /// The columns that stand out in this window in every line.
    pub(crate) fn columns_behind(&self, here: Pos) -> Vec<(usize, Look)> {
        let mut found = Vec::new();
        if self.editor.flag("cursorcolumn") {
            let column = self.cursor_column(&self.rows(), here);
            found.push((column, self.look_of(Part::CursorColumn)));
        }
        let value = self.editor.value("colorcolumn");
        if !value.is_empty() {
            let look = self.look_of(Part::ColorColumn);
            let named = columns(value, self.editor.num("textwidth")).unwrap_or_default();
            found.extend(named.into_iter().map(|column| (column, look)));
        }
        found
    }

    /// Where the lines on the screen have what `:match` and matchadd() mark, from the least
    /// to the most important mark.
    pub(crate) fn marked_on_screen(
        &self,
        shown: &[usize],
        current: bool,
    ) -> Vec<(Look, Vec<Places>)> {
        let marks = self.editor.matches.iter();
        let mut found: Vec<_> = marks
            .map(|mark| {
                let look = self.editor.colors.named(&mark.group);
                let places = match &mark.re {
                    Some(re) => self.places_of(re, shown, |_| true),
                    None => self.places_given(&mark.places, shown),
                };
                (look, places)
            })
            .collect();
        // Measured: only in the window with the cursor.
        if let Some(pair) = current.then(|| self.bracket_pair()).flatten() {
            let mut places = vec![Places::new(); shown.len()];
            for pos in pair {
                let end = next(self.line(pos.row), pos.col);
                if let Ok(at) = shown.binary_search(&pos.row) {
                    places[at].push((pos.col, end));
                }
            }
            found.push((self.look_of(Part::MatchParen), places));
        }
        found
    }

    /// The places of matchaddpos(), as far as they are on the screen.
    fn places_given(&self, given: &[Vec<usize>], shown: &[usize]) -> Vec<Places> {
        let mut found = vec![Places::new(); shown.len()];
        for place in given {
            let Some(at) = place.first().and_then(|row| shown.binary_search(row).ok()) else {
                continue;
            };
            let length = self.line(place[0]).len();
            let (from, to) = match place[1..] {
                [col, count] => (col - 1, col.saturating_add(count) - 1),
                _ => (0, length),
            };
            if from < length {
                found[at].push((from, to.min(length)));
            }
        }
        found.iter_mut().for_each(|places| places.sort_unstable());
        found
    }

    /// The bracket at the cursor, or before it while text is typed, and the other one of its
    /// pair on the screen. Of those outside of comments and texts only such ones count.
    fn bracket_pair(&self) -> Option<[Pos; 2]> {
        if !self.editor.colors.brackets {
            return None;
        }
        let line = self.line(self.pos.row);
        let known = pairs(self.editor.value("matchpairs")).unwrap_or_default();
        let known = known.iter().filter(|pair| pair.0 != pair.1);
        let mut pos = self.pos;
        let mut found = None;
        for turn in 0..=usize::from(self.inserting && pos.col > 0) {
            if turn > 0 {
                pos.col = prev(line, pos.col);
            }
            let rest = line.get(pos.col..).unwrap_or_default();
            found = known.clone().find_map(|&(open, close)| match () {
                () if rest.starts_with(open) => Some((close, open, false)),
                () if rest.starts_with(close) => Some((open, close, true)),
                () => None,
            });
            if found.is_some() {
                break;
            }
        }
        let (wanted, other, back) = found?;
        let first = [wanted[0], other[0]];
        let bottom = self.bottom().min(self.end());
        let inside = |pos: Pos| is_text(self.kinds(pos.row).at(pos.col));
        let text = inside(pos);
        let (mut depth, mut row, mut read) = (0, pos.row, 0);
        loop {
            let line = self.line(row);
            read += line.len();
            if read > FAR || bu_lines::interrupted() {
                return None;
            }
            let mut kinds = None;
            let mut marks: Vec<usize> = (0..line.len())
                .filter(|&col| first.contains(&line[col]))
                .filter(|&col| row != pos.row || if back { col < pos.col } else { col > pos.col })
                .filter(|&col| {
                    let kinds = kinds.get_or_insert_with(|| self.kinds(row));
                    text || !is_text(kinds.at(col))
                })
                .collect();
            if back {
                marks.reverse();
            }
            for col in marks {
                if line[col..].starts_with(other) {
                    depth += 1;
                } else if line[col..].starts_with(wanted) {
                    if depth == 0 {
                        return Some([pos, Pos::new(row, col)]);
                    }
                    depth -= 1;
                }
            }
            row = match back {
                true if row > self.top => row - 1,
                false if row < bottom => row + 1,
                _ => return None,
            };
        }
    }
}
