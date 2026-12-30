//! The text of a box: what happens to its blanks, the colors in it, and its lines.
use crate::options::{Common, Flag};
use bu_boxes::{
    text::{breaks, visible, width},
    Area, Grid, Style,
};
use std::ops::Range;

/// What the sequences of `--colors` change.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Tint {
    fore: Option<u8>,
    bold: Option<bool>,
    underline: Option<bool>,
    reverse: Option<bool>,
}

impl Tint {
    fn on(self, style: Style) -> Style {
        Style {
            fore: match style.fore {
                Some(_) => self.fore.or(style.fore),
                // The terminal has no colors.
                None => None,
            },
            back: style.back,
            bold: self.bold.unwrap_or(style.bold),
            underline: self.underline.unwrap_or(style.underline),
            reverse: self.reverse.unwrap_or(false) != style.reverse,
        }
    }
}

/// A line, and from which place on it has which tint.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct Line {
    text: String,
    tints: Vec<(usize, Tint)>,
}

impl Line {
    /// The columns of a tab, and how far its first stop is moved to the left.
    fn new(line: &[u8], colors: bool, tab: (usize, usize), tint: &mut Tint) -> Self {
        let mut new = Self {
            text: String::new(),
            tints: vec![(0, *tint)],
        };
        let mut rest = line;
        while !rest.is_empty() {
            let end = (0..rest.len())
                .find(|&i| rest[i] == b'\t' || colors && rest[i..].starts_with(b"\\Z"))
                .unwrap_or(rest.len());
            new.text.push_str(&visible(&rest[..end]));
            rest = &rest[end..];
            match rest {
                [b'\t', after @ ..] => {
                    let at = width(&new.text);
                    new.text
                        .extend(std::iter::repeat_n(' ', tab.0 - (at + tab.1) % tab.0));
                    rest = after;
                }
                [b'\\', b'Z', letter, after @ ..] => {
                    match letter {
                        b'0'..=b'7' => tint.fore = Some(letter - b'0'),
                        b'b' | b'B' => tint.bold = Some(*letter == b'b'),
                        b'u' | b'U' => tint.underline = Some(*letter == b'u'),
                        b'r' | b'R' => tint.reverse = Some(*letter == b'r'),
                        b'n' => *tint = Tint::default(),
                        _ => {}
                    }
                    new.tints.push((new.text.len(), *tint));
                    rest = after;
                }
                [_, _, after @ ..] => rest = after,
                _ => {}
            }
        }
        new
    }

    /// A text of one line, a title for example, with its colors if the options want them.
    pub fn one(text: &[u8], common: &Common) -> Self {
        Self::new(text, common.is(Flag::Colors), (8, 0), &mut Tint::default())
    }

    /// The parts of a text between separators. A color reaches into the next part.
    pub fn split(text: &[u8], separator: &[u8], common: &Common) -> Vec<Self> {
        let (mut tint, mut rest) = (Tint::default(), Some(text));
        let mut parts = Vec::new();
        while let Some(text) = rest {
            let end = match separator.is_empty() {
                true => None,
                false => text.windows(separator.len()).position(|w| w == separator),
            };
            rest = end.map(|end| &text[end + separator.len()..]);
            let part = &text[..end.unwrap_or(text.len())];
            let colors = common.is(Flag::Colors);
            parts.push(Self::new(part, colors, (8, 0), &mut tint));
        }
        parts
    }

    /// Put another one behind this one, with blanks up to so many columns of its own.
    pub fn append(&mut self, part: &Self, columns: usize) {
        let start = self.text.len();
        let blanks = columns.saturating_sub(part.width());
        self.text.push_str(&part.text);
        self.text.extend(std::iter::repeat_n(' ', blanks));
        let tints = part.tints.iter().map(|t| (t.0 + start, t.1));
        self.tints.extend(tints);
    }

    /// Take the blanks at the end away.
    pub fn trim_end(&mut self) {
        *self = self.part(0..self.text.trim_end().len());
    }

    pub fn width(&self) -> usize {
        width(&self.text)
    }

    fn tint_at(&self, at: usize) -> Tint {
        let last = self.tints.iter().rfind(|t| t.0 <= at);
        last.map(|t| t.1).unwrap_or_default()
    }

    fn part(&self, range: Range<usize>) -> Self {
        let mut tints = vec![(0, self.tint_at(range.start))];
        let inside = self
            .tints
            .iter()
            .filter(|t| t.0 > range.start && t.0 < range.end);
        tints.extend(inside.map(|t| (t.0 - range.start, t.1)));
        Self {
            text: self.text[range].to_owned(),
            tints,
        }
    }

    /// What is left of it behind so many columns.
    pub fn behind_column(&self, columns: usize) -> Self {
        let (bytes, used) = bu_boxes::text::fitting(&self.text, columns);
        let all = self.text.len();
        let next = bu_boxes::text::clusters(&self.text[bytes..]).next();
        let Some(wide) = next.filter(|_| used < columns) else {
            return self.part(bytes..all);
        };
        // Half of a wide character is a blank, which has the color of the character.
        let mut rest = self.part(bytes + wide.len()..all);
        rest.text.insert(0, ' ');
        rest.tints.iter_mut().for_each(|t| t.0 += 1);
        rest.tints.insert(0, (0, self.tint_at(bytes)));
        rest
    }

    /// Write it, from a column to before another one.
    pub fn draw(&self, grid: &mut Grid, row: usize, left: usize, end: usize, style: Style) {
        let mut column = left;
        for (i, &(from, tint)) in self.tints.iter().enumerate() {
            let to = self.tints.get(i + 1).map_or(self.text.len(), |t| t.0);
            column = grid.put_within(row, column, end, tint.on(style), &self.text[from..to]);
        }
    }

    /// Give its colors to a text that was written there in another way.
    pub fn tint(&self, grid: &mut Grid, row: usize, left: usize, end: usize) {
        for (i, &(from, tint)) in self.tints.iter().enumerate() {
            let to = self.tints.get(i + 1).map_or(self.text.len(), |t| t.0);
            let start = left + width(&self.text[..from]);
            let columns = width(&self.text[from..to]).min(end.saturating_sub(start));
            grid.restyle(Area::new(row, start, 1, columns), |style| tint.on(style));
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// Whether a text stands in it, without regard to case.
    pub fn find(&self, what: &str) -> bool {
        self.text.to_lowercase().contains(&what.to_lowercase())
    }
}

#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct Text(pub Vec<Line>);

impl Text {
    /// The text of a box, with its blanks as the options want them.
    pub fn new(text: &[u8], common: &Common) -> Self {
        let text = blanks(text, common);
        // The tab stops count from the frame of the box.
        Self::of_lines(&text, common.is(Flag::Colors), (8, 2))
    }

    /// Lines as they are, those of a file for example.
    pub fn of_lines(text: &[u8], colors: bool, tab: (usize, usize)) -> Self {
        let mut tint = Tint::default();
        let lines = text.split(|&b| b == b'\n');
        Self(
            lines
                .map(|line| Line::new(line, colors, tab, &mut tint))
                .collect(),
        )
    }

    pub fn wrap(&self, columns: usize) -> Vec<Line> {
        let mut parts = Vec::new();
        for line in &self.0 {
            let ranges = breaks(&line.text, columns).into_iter();
            parts.extend(ranges.map(|range| line.part(range)));
        }
        parts
    }

    /// The columns of all its characters, and of its longest word.
    pub fn measure(&self) -> (usize, usize) {
        let all = self.0.iter().map(Line::width).sum::<usize>() + self.0.len().saturating_sub(1);
        let words = self.0.iter().flat_map(|line| line.text.split(' '));
        (all, words.map(width).max().unwrap_or(0))
    }
}

/// The table of dialog(1) under "Whitespace Options".
fn blanks(text: &[u8], common: &Common) -> Vec<u8> {
    let expands = !common.is(Flag::NoNlExpand) && text.windows(2).any(|w| w == b"\\n");
    let wraps = common.is(Flag::CrWrap);
    let collapses = !common.is(Flag::NoCollapse);
    let mut new = Vec::with_capacity(text.len());
    if expands {
        let mut bytes = text.iter().copied().peekable();
        while let Some(byte) = bytes.next() {
            match byte {
                b'\\' if bytes.peek() == Some(&b'n') => {
                    bytes.next();
                    new.push(b'\n');
                }
                b'\n' if !wraps => new.push(b' '),
                b'\t' if collapses => new.push(b' '),
                byte => new.push(byte),
            }
        }
        return new;
    }
    let trims = common.is(Flag::Trim);
    if !trims && !collapses {
        return text.to_vec();
    }
    for &byte in text {
        let blank = matches!(byte, b' ' | b'\t') || byte == b'\n' && trims && !wraps;
        match blank {
            false => new.push(byte),
            true if new.last() == Some(&b' ') || trims && new.is_empty() => {}
            true => new.push(b' '),
        }
    }
    new
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    #[test]
    fn blanks_follow_the_table() {
        let turned = |flags: &[Flag], text: &str| {
            let mut common = Common::new(&Config::default());
            flags.iter().for_each(|&flag| common.set(flag, true));
            String::from_utf8(blanks(text.as_bytes(), &common)).expect("text")
        };
        use Flag::{CrWrap, NoCollapse, NoNlExpand, Trim};
        assert_eq!(turned(&[], "a\t \nb\\nc"), "a   b\nc");
        assert_eq!(turned(&[CrWrap], "a\nb\\nc"), "a\nb\nc");
        assert_eq!(turned(&[NoCollapse], "a\tb\\nc"), "a\tb\nc");
        assert_eq!(turned(&[NoNlExpand], "a  \t\nb\\nc"), "a \nb\\nc");
        assert_eq!(turned(&[], "a  b\nc"), "a b\nc");
        assert_eq!(turned(&[NoCollapse], "a  b\nc"), "a  b\nc");
        assert_eq!(turned(&[Trim], "  a  \n b"), "a b");
        assert_eq!(turned(&[Trim, CrWrap], "a  \n b"), "a \n b");
    }

    #[test]
    fn half_a_character_moves_the_colors() {
        let text = "\u{65e5}\\Z1\u{e9}\\Z2b";
        let line = Line::new(text.as_bytes(), true, (8, 0), &mut Tint::default());
        let color = |fore| Tint {
            fore: Some(fore),
            ..Tint::default()
        };
        let rest = line.behind_column(1);
        assert_eq!(rest.text, " \u{e9}b");
        let tints = [(0, Tint::default()), (1, color(1)), (3, color(2))];
        assert_eq!(rest.tints, tints);
        assert_eq!(line.behind_column(2).text, "\u{e9}b");
        assert_eq!(line.behind_column(9).text, "");
    }

    #[test]
    fn columns_keep_their_colors() {
        let mut common = Common::new(&Config::default());
        common.set(Flag::Colors, true);
        let parts = Line::split(b"a\\Z1b||c||", b"||", &common);
        let mut line = Line::default();
        parts.iter().for_each(|part| line.append(part, 4));
        assert_eq!(line.text, "ab  c       ");
        line.trim_end();
        assert_eq!((line.text(), line.width()), ("ab  c", 5));
        assert_eq!(line.tint_at(4).fore, Some(1));
    }

    #[test]
    fn a_color_reaches_into_the_next_line() {
        let text = Text::of_lines(b"a \\Z1b c\\Zn d", true, (8, 0));
        assert_eq!(text.0[0].text, "a b c d");
        let parts = text.wrap(3);
        let red = Tint {
            fore: Some(1),
            ..Tint::default()
        };
        assert_eq!(parts[0].tints, [(0, Tint::default()), (2, red)]);
        assert_eq!(parts[1].tints, [(0, red), (1, Tint::default())]);
    }
}
