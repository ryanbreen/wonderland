//! What the indents of a YAML text say: which line belongs to which. The operator = compares
//! this before and after, so that new indents never change it. YAML 1.2.2, 6.1 and 8.1.
use crate::styles::{after_key, bare, plain, Flow};
use crate::texts::Below;
use std::cmp::Ordering;
use std::ops::Range;

/// What the blanks in front of a line say.
#[derive(Clone, Copy, PartialEq)]
enum Place {
    /// It is not certain what the line is.
    Unsure,
    Blank,
    Remark,
    /// A line of a literal block, with the blanks that belong to the text.
    Text(usize),
    /// A list in brackets or a text in quotation marks goes on, on this side of its parent.
    GoesOn(Ordering),
    /// A part of an earlier line, by its number and its place there, is the parent, or in the
    /// same column.
    In(usize, usize, bool),
    Top,
}

/// A literal block: the column of its parent, its own, and the longest line of blanks before
/// its first text.
struct Block {
    parent: isize,
    own: Option<usize>,
    longest: usize,
}

#[derive(Default)]
pub(crate) struct Nesting {
    places: Vec<Place>,
    /// Where the entries of the top level start.
    starts: Vec<usize>,
    /// The dashes, the keys, and the texts that are around the next line: the column of each,
    /// its line, and its place there.
    open: Vec<(usize, usize, usize)>,
    flow: Flow,
    parent: isize,
    block: Option<Block>,
    /// The document has a line.
    any: bool,
    /// No line is certain up to the next document, or up to the next line of the top level.
    lost: bool,
    late: bool,
}

/// Whether nothing but a comment is behind a value.
fn ends(rest: &[u8]) -> bool {
    let text = rest.trim_ascii_start();
    text.is_empty() || text.len() < rest.len() && text[0] == b'#'
}

/// What starts a literal block, with the number that can say how deep it is.
fn header(value: &[u8]) -> Option<Option<usize>> {
    let (b'|' | b'>', rest) = value.split_first()? else {
        return None;
    };
    let marks = rest.iter().take_while(|b| b"+-123456789".contains(b));
    let (marks, rest) = rest.split_at(marks.count());
    let deep = marks.iter().find(|b| b.is_ascii_digit());
    let deep = deep.map(|b| usize::from(b - b'0'));
    (marks.len() < 3 && ends(rest)).then_some(deep)
}

impl Nesting {
    /// `whole` says that the first line that is read is the first of the file.
    pub(crate) fn new(whole: bool) -> Self {
        Self {
            late: !whole,
            ..Self::default()
        }
    }
    pub(crate) fn read(&mut self, line: &[u8], below: Below) {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let place = self.place(line, below);
        self.places.push(place);
    }
    /// Whether the last line that was read starts an entry of the top level.
    pub(crate) fn starts(&self) -> bool {
        self.starts.last() == self.places.len().checked_sub(1).as_ref()
    }
    /// The entry that was read last is not certain.
    pub(crate) fn doubt(&mut self) {
        let start = self.starts.last().copied().unwrap_or(0);
        if let Some(place) = self.places.get_mut(start) {
            *place = Place::Unsure;
        }
    }
    /// No more lines come.
    pub(crate) fn end(&mut self) {
        if self.flow.is_open() {
            self.doubt();
        }
    }
    /// The entries whose lines are not all certain, or that say something else in another text.
    pub(crate) fn changed<'a>(&'a self, new: &'a Self) -> impl Iterator<Item = Range<usize>> + 'a {
        let starts = std::iter::once(0).chain(self.starts.iter().copied());
        let ends = self.starts.iter().copied().chain([self.places.len()]);
        starts.zip(ends).map(|(from, to)| from..to).filter(|entry| {
            let (old, new) = (&self.places[entry.clone()], new.places.get(entry.clone()));
            old.contains(&Place::Unsure) || new != Some(old)
        })
    }

    fn place(&mut self, line: &[u8], below: Below) -> Place {
        let row = self.places.len();
        let col = line.iter().take_while(|&&b| b == b' ').count();
        let text = line[col..].trim_ascii_end();
        if col == 0 && matches!(text, b"---" | b"..." | [b'-', b'-', b'-', b' ', ..]) {
            self.end();
            self.starts.push(row);
            *self = Self {
                places: std::mem::take(&mut self.places),
                starts: std::mem::take(&mut self.starts),
                lost: !bare(text[3..].trim_ascii_start()).is_empty(),
                ..Self::default()
            };
            return Place::Top;
        }
        let said = !text.is_empty() && text[0] != b'#';
        self.late &= col > 0 || !said;
        if self.lost || self.late {
            return Place::Unsure;
        }
        if self.flow.is_open() {
            return match self.flow.read(text) {
                _ if text.is_empty() => Place::Blank,
                Some(end) if !ends(&text[end..]) => Place::Unsure,
                _ => Place::GoesOn((col as isize).cmp(&self.parent)),
            };
        }
        if let Some(block) = &mut self.block {
            let blanks = col == line.len();
            match block.own {
                Some(own) if blanks || col >= own => return Place::Text(col.saturating_sub(own)),
                None if blanks => {
                    block.longest = block.longest.max(col);
                    return Place::Text(0);
                }
                None if col as isize > block.parent => {
                    block.own = Some(col);
                    return match block.longest > col {
                        true => Place::Unsure,
                        false => Place::Text(0),
                    };
                }
                _ if text.is_empty() => return Place::Unsure,
                _ => {}
            }
            let between = said && col as isize > block.parent;
            self.block = None;
            if between {
                return Place::Unsure;
            }
        }
        match text.first() {
            None => return Place::Blank,
            Some(b'#') => return Place::Remark,
            Some(b'\t') => return Place::Unsure,
            _ => {}
        }
        self.open.retain(|(other, ..)| *other <= col);
        let around = self.open.last().copied();
        let outside = around.is_none() && self.any;
        if outside {
            // It is in front of the first line.
            self.doubt();
        }
        if col == 0 {
            self.starts.push(row);
        }
        self.any = true;
        let same = around.is_some_and(|(other, ..)| other == col);
        if same {
            self.open.pop();
        }
        match self.opens(text, col, row, below) {
            true if !outside => around.map_or(Place::Top, |(_, row, at)| Place::In(row, at, same)),
            _ => Place::Unsure,
        }
    }

    /// Read the dashes, the key, and the value of a line. Says whether they are certain.
    fn opens(&mut self, text: &[u8], col: usize, row: usize, below: Below) -> bool {
        let around = self.open.last().map(|(col, ..)| *col);
        let (mut at, mut last) = (0, None);
        while let [b'-' | b'?' | b':', rest @ ..] = &text[at..] {
            if !matches!(rest, [] | [b' ', ..]) {
                break;
            }
            self.open.push((col + at, row, at));
            last = Some(col + at);
            at += 1 + rest.iter().take_while(|&&b| b == b' ').count();
        }
        let content = &text[at..];
        match content.first() {
            None | Some(b'#') => return true,
            Some(b'\t') => return false,
            _ => self.open.push((col + at, row, at)),
        }
        let mut value = bare(content);
        if let Some(end) = after_key(value) {
            last = Some(col + at);
            value = bare(value[end..].trim_ascii());
        }
        let parent = last.or(around).map_or(-1, |col| col as isize);
        match value.first() {
            None => true,
            Some(b'|' | b'>') => {
                let Some(deep) = header(value).filter(|_| last.is_some()) else {
                    return false;
                };
                self.block = Some(Block {
                    parent,
                    own: deep.map(|deep| parent.max(0) as usize + deep),
                    longest: 0,
                });
                true
            }
            Some(b'"' | b'\'' | b'[' | b'{') => {
                self.parent = parent;
                let end = self.flow.read(value);
                if self.flow.is_open() && !below.ends_flow(self.flow) {
                    self.flow = Flow::default();
                }
                end.is_none_or(|end| ends(&value[end..]))
            }
            _ => {
                // More than one line can be a plain text, which can look like something else.
                let value = plain(value);
                let end = value.rsplit(|&b| b == b' ').next().unwrap_or_default();
                header(end).is_none() && after_key(value).is_none()
            }
        }
    }
}
