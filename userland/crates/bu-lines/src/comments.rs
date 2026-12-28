//! The option comments, and what starts the lines of a comment. Vim's reference manual,
//! format-comments. What it leaves open was measured with the reference.
use super::Editor;

pub(crate) const NO_COLON: &str = "Missing colon";
pub(crate) const EMPTY: &str = "Zero length string";

/// Where a part of a comment comes.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Place {
    Each,
    /// Only on the first line, as the mark of an item in a list.
    First,
    Start,
    Middle,
    End,
}
#[derive(Clone, Copy, Debug, PartialEq)]
enum Align {
    None,
    Left,
    Right,
}
#[derive(Clone, Debug)]
struct Part {
    place: Place,
    align: Align,
    /// A blank has to follow.
    blank: bool,
    /// The marks can be inside one another.
    nested: bool,
    /// The command O does not look for it.
    not_above: bool,
    /// The last character of the end, typed first on a line, ends the comment.
    quick: bool,
    offset: isize,
    text: Vec<u8>,
}

/// The parts of the option comments.
pub struct Comments(Vec<Part>);

/// The marks that a line starts with.
#[derive(Clone, Debug, PartialEq)]
pub struct Leader {
    /// Where the last mark starts, and where the text of the line does after the blanks.
    pub at: usize,
    pub bytes: usize,
    part: usize,
    /// How many marks are inside one another.
    depth: usize,
}

/// What a new line starts with after another one.
#[derive(Clone, Debug, PartialEq)]
pub enum After {
    /// Nothing of a comment.
    Nothing,
    /// These bytes, which have the indent.
    Marks(Vec<u8>, Option<End>),
    /// The comment has ended, and the text goes on under this start of it.
    Ended(Vec<u8>),
}
/// How a comment can be ended with one key: which one, and what the line starts with then.
#[derive(Clone, Debug, PartialEq)]
pub struct End {
    pub key: u8,
    pub text: Vec<u8>,
}

fn blank(b: &u8) -> bool {
    matches!(b, b' ' | b'\t')
}
fn blanks(line: &[u8]) -> usize {
    line.iter().take_while(|b| blank(b)).count()
}
fn holds(line: &[u8], text: &[u8]) -> bool {
    text.is_empty() || line.windows(text.len()).any(|part| part == text)
}

impl Comments {
    /// Read a value of comments, or say what is wrong with it, and with which letter.
    pub(crate) fn parse(value: &[u8]) -> std::result::Result<Self, (&'static str, Option<u8>)> {
        let mut parts = Vec::new();
        for item in super::settings::items(value) {
            if item.is_empty() {
                continue;
            }
            let at = item
                .iter()
                .position(|&b| b == b':')
                .ok_or((NO_COLON, None))?;
            let (mut flags, text) = (&item[..at], &item[at + 1..]);
            if text.is_empty() {
                return Err((EMPTY, None));
            }
            let mut part = Part {
                place: Place::Each,
                align: Align::None,
                blank: false,
                nested: false,
                not_above: false,
                quick: false,
                offset: 0,
                text: text.to_vec(),
            };
            while let Some((&flag, rest)) = flags.split_first() {
                flags = rest;
                match flag {
                    b's' => part.place = Place::Start,
                    b'm' => part.place = Place::Middle,
                    b'e' => part.place = Place::End,
                    b'f' => part.place = Place::First,
                    b'b' => part.blank = true,
                    b'n' => part.nested = true,
                    b'O' => part.not_above = true,
                    b'x' => part.quick = true,
                    b'l' => part.align = Align::Left,
                    b'r' => part.align = Align::Right,
                    b'-' | b'0'..=b'9' => {
                        let digits = flags.iter().take_while(|b| b.is_ascii_digit()).count();
                        let (more, rest) = flags.split_at(digits);
                        let number = [&[flag][..], more].concat();
                        let number = std::str::from_utf8(&number).ok();
                        // A sign alone says nothing.
                        part.offset = number.and_then(|n| n.parse().ok()).unwrap_or(0);
                        part.offset = part.offset.clamp(-1000, 1000);
                        flags = rest;
                    }
                    _ => return Err((super::status::ILLEGAL, Some(flag))),
                }
            }
            parts.push(part);
        }
        Ok(Self(parts))
    }

    /// Whether a part is at a place of a line, and where it ends.
    fn is_at(&self, part: usize, line: &[u8], at: usize) -> Option<usize> {
        let part = &self.0[part];
        // Blanks that a part starts with are any blanks before it.
        let text = &part.text[blanks(&part.text)..];
        let apart = text.len() == part.text.len() || at > 0 && blank(&line[at - 1]);
        let end = at + text.len();
        let fits = apart && line[at..].starts_with(text);
        (fits && (!part.blank || line.get(end).is_none_or(blank))).then_some(end)
    }
    /// The next part of the same comment that comes at such a place.
    fn next(&self, from: usize, place: Place) -> Option<usize> {
        let rest = &self.0[from + 1..];
        let end = rest.iter().position(|part| part.place == Place::Start);
        let rest = &rest[..end.unwrap_or(rest.len())];
        rest.iter()
            .position(|part| part.place == place)
            .map(|at| from + 1 + at)
    }

    /// The marks that a line starts with, or with `above` those that O looks for.
    pub fn leader(&self, line: &[u8], above: bool) -> Option<Leader> {
        let (mut at, mut found) = (blanks(line), None);
        let mut depth = 0;
        loop {
            let wanted = |part: &Part| (depth == 0 || part.nested) && !(above && part.not_above);
            let mut parts = (0..self.0.len()).filter(|&part| wanted(&self.0[part]));
            let Some((mut part, mut end)) =
                parts.find_map(|part| Some((part, self.is_at(part, line, at)?)))
            else {
                return found;
            };
            if self.0[part].place == Place::Middle {
                // What starts as the middle can be the end.
                let last = self.next(part, Place::End);
                if let Some((last, there)) =
                    last.and_then(|last| Some((last, self.is_at(last, line, at)?)))
                {
                    (part, end) = (last, there);
                }
            }
            let bytes = end + blanks(&line[end..]);
            depth += 1;
            found = Some(Leader {
                at,
                bytes,
                part,
                depth,
            });
            if !self.0[part].nested {
                return found;
            }
            at = bytes;
        }
    }

    /// Whether the marks are only for the first line of an item.
    pub fn is_item(&self, leader: &Leader) -> bool {
        self.0[leader.part].place == Place::First
    }
    /// Whether the marks end a comment.
    pub fn is_end(&self, leader: &Leader) -> bool {
        self.0[leader.part].place == Place::End
    }
    /// Whether a comment that a line starts or goes on with has its end there too.
    fn is_closed(&self, line: &[u8], leader: &Leader) -> bool {
        match self.0[leader.part].place {
            Place::End => true,
            Place::Start | Place::Middle => self
                .next(leader.part, Place::End)
                .is_some_and(|end| holds(&line[leader.bytes..], self.0[end].text.trim_ascii())),
            _ => false,
        }
    }

    /// Whether the text of a line goes on in that of the next one, as a paragraph does.
    pub fn go_on(&self, line: &[u8], leader: Option<&Leader>, next: Option<&Leader>) -> bool {
        let (Some(one), Some(two)) = (leader, next) else {
            // The lines of an item after its first have no marks.
            return next.is_none() && leader.is_none_or(|one| self.is_item(one));
        };
        let (first, second) = (&self.0[one.part], &self.0[two.part]);
        match (first.place, second.place) {
            (Place::First, _) | (_, Place::First | Place::Start | Place::End) => false,
            (Place::Start, _) => {
                self.next(one.part, Place::Middle) == Some(two.part) && !self.is_closed(line, one)
            }
            (Place::End, _) => false,
            _ => one.part == two.part && one.depth == two.depth,
        }
    }

    /// What a new line starts with after a line with these marks, or above it.
    pub fn after(&self, line: &[u8], leader: &Leader, above: bool, indents: bool) -> After {
        let part = &self.0[leader.part];
        let kept = |bytes: &[u8]| {
            let kept = bytes.iter().map(|&b| if b == b'\t' { b } else { b' ' });
            kept.collect::<Vec<u8>>()
        };
        if above && part.place == Place::Start {
            return After::Nothing;
        }
        if !above && self.is_closed(line, leader) {
            let first = self.0[..=leader.part].iter();
            let first = first.rev().find(|part| part.place == Place::Start);
            return After::Ended(first.map_or(Vec::new(), |part| part.text.clone()));
        }
        let head = &line[..leader.at];
        let end = self.next(leader.part, Place::End);
        // What the line starts with, its marks, and the blanks after them.
        let (before, middle, mut rest) = match part.place {
            Place::Each => return After::Marks(line[..leader.bytes].to_vec(), None),
            Place::First => return After::Marks(kept(&line[..leader.bytes]), None),
            Place::Middle => {
                let end = leader.at + part.text.trim_ascii_start().len();
                (
                    head.to_vec(),
                    leader.part,
                    line[end.min(leader.bytes)..leader.bytes].to_vec(),
                )
            }
            Place::End => {
                let parts = &self.0[..leader.part];
                let Some(middle) = parts.iter().rposition(|part| part.place == Place::Middle)
                else {
                    return After::Nothing;
                };
                (head.to_vec(), middle, Vec::new())
            }
            Place::Start => {
                let Some(middle) = self.next(leader.part, Place::Middle) else {
                    return After::Nothing;
                };
                let text = &self.0[middle].text;
                let mut before = if indents { head.to_vec() } else { Vec::new() };
                // The text of the new line goes under that of this one, if there is room.
                let mut width = text.len();
                let short = part.text.len().saturating_sub(width);
                if part.align == Align::Right {
                    before.extend(vec![b' '; short]);
                    width += short;
                }
                if part.offset < 0 {
                    let less = part.offset.unsigned_abs();
                    let spaces = before.iter().rev().take_while(|&&b| b == b' ').count();
                    before.truncate(before.len() - spaces.min(less));
                } else {
                    before.extend(vec![b' '; part.offset.unsigned_abs()]);
                    width += part.offset.unsigned_abs();
                }
                let marks = leader.at + part.text.trim_ascii_start().len();
                let gap = &line[marks..leader.bytes];
                let rest = if gap.contains(&b'\t') {
                    gap.to_vec()
                } else {
                    vec![b' '; (part.text.len() + gap.len()).saturating_sub(width)]
                };
                if gap.is_empty() && part.align == Align::Right && rest.is_empty() {
                    (before, middle, b" ".to_vec())
                } else if gap.is_empty() {
                    (before, middle, rest)
                } else {
                    // The blank that has to follow is there already, or it had no room.
                    let marks = [&before[..], text, &rest].concat();
                    return After::Marks(marks, self.quick(end, &before));
                }
            }
        };
        let middle = &self.0[middle];
        if middle.blank && rest.is_empty() {
            rest.push(b' ');
        }
        let end = self.quick(end.or(Some(leader.part)), &before);
        let text = &middle.text[..];
        let text = if part.place == Place::Start {
            text
        } else {
            text.trim_ascii_start()
        };
        After::Marks([&before[..], text, &rest].concat(), end)
    }
    /// The key that ends a comment, if one alone does.
    fn quick(&self, end: Option<usize>, before: &[u8]) -> Option<End> {
        let part = self
            .0
            .get(end?)
            .filter(|part| part.place == Place::End && part.quick)?;
        Some(End {
            key: *part.text.last()?,
            text: [before, part.text.trim_ascii_start()].concat(),
        })
    }

    /// Where a comment starts that comes after other text and goes up to the end of the line,
    /// or without `whole` one that can also go on in the next line. Measured: that one needs no
    /// blank before it.
    pub fn trailing(&self, line: &[u8], whole: bool) -> Option<Leader> {
        let from = blanks(line);
        // Where the end of each comment is for the last time, so that a line with many starts
        // is not searched again for each of them.
        let last_end = |part| {
            let text = self.0[self.next(part, Place::End)?].text.trim_ascii();
            line.windows(text.len().max(1))
                .rposition(|part| part.starts_with(text))
        };
        let starts = |part: &Part| !whole && part.place == Place::Start;
        let ends: Vec<_> = (0..self.0.len())
            .map(|part| starts(&self.0[part]).then(|| last_end(part))?)
            .collect();
        (from..line.len())
            .filter(|&at| at > 0 && (!whole || blank(&line[at - 1])))
            .find_map(|at| {
                let wanted = |part: &usize| match self.0[*part].place {
                    Place::Each => !self.0[*part].nested,
                    Place::Start => !whole,
                    _ => false,
                };
                let mut parts = (0..self.0.len()).filter(wanted);
                let (part, end) =
                    parts.find_map(|part| Some((part, self.is_at(part, line, at)?)))?;
                let bytes = end + blanks(&line[end..]);
                let leader = Leader {
                    at,
                    bytes,
                    part,
                    depth: 1,
                };
                let closed = ends[part].is_some_and(|end| end >= bytes);
                (!closed).then_some(leader)
            })
    }

    /// What the marks of the next line take when the two are joined.
    pub(crate) fn dropped(&self, line: &[u8], next: &[u8]) -> usize {
        let Some(after) = self.leader(next, false).filter(|after| !self.is_end(after)) else {
            return 0;
        };
        let open = match self.leader(line, false) {
            Some(leader) => !self.is_closed(line, &leader),
            None => self.trailing(line, false).is_some(),
        };
        let marks = &next[..after.bytes];
        match open {
            true => marks.len() - marks.iter().rev().take_while(|b| blank(b)).count(),
            false => 0,
        }
    }
}

impl Editor {
    /// What starts the lines of a comment in this file.
    pub fn comments(&self) -> Comments {
        // The option takes no value that has a mistake.
        Comments::parse(self.value("comments")).unwrap_or(Comments(Vec::new()))
    }
    /// Whether formatoptions has a letter.
    pub fn formats(&self, letter: u8) -> bool {
        self.value("formatoptions").contains(&letter)
    }
}

/// Where the text of an item of a numbered list starts, as formatlistpat finds it.
pub fn numbered(line: &[u8], from: usize) -> Option<usize> {
    let rest = &line[from..];
    let start = blanks(rest);
    let digits = rest[start..]
        .iter()
        .take_while(|b| b.is_ascii_digit())
        .count();
    let after = rest.get(start + digits).filter(|_| digits > 0)?;
    if !b"]:.)}\t ".contains(after) {
        return None;
    }
    let end = start + digits + 1;
    let end = from + end + blanks(&rest[end..]);
    (end < line.len()).then_some(end)
}
