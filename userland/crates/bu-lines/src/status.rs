//! The formats of statusline, rulerformat, and tabline: Vim's reference manual, statusline.
use crate::{
    more::{COLORS, SCRIPT},
    Result,
};

pub(crate) const ILLEGAL: &str = "Illegal character";
pub(crate) const UNBALANCED: &str = "Unbalanced groups";
/// The items that show something of the text. Those for a quickfix list, a preview, a keymap,
/// a help file, or a file type show nothing, because there are none of these here.
const FIELDS: &[u8] = b"fFtmMrRhHwWyYqknlLcvVpPbBoOa";

pub enum Item {
    Text(Vec<u8>),
    Field(u8, Size),
    Group(Vec<Item>, Size),
    /// What comes after it is at the right end.
    Spread,
    /// A line that is too long is cut here.
    Cut,
}

#[derive(Clone, Copy)]
pub struct Size {
    pub left: bool,
    pub zeros: bool,
    pub least: usize,
    pub most: usize,
}

/// Read a format, or say what is wrong with it.
pub fn parse(format: &[u8]) -> Result<Vec<Item>> {
    match format.starts_with(b"%!") {
        true => Err(SCRIPT),
        false => items(&mut &format[..], false),
    }
}
fn items(rest: &mut &[u8], inside: bool) -> Result<Vec<Item>> {
    let mut found = Vec::new();
    while let Some((&b, tail)) = rest.split_first() {
        *rest = tail;
        if b != b'%' {
            match found.last_mut() {
                Some(Item::Text(text)) => text.push(b),
                _ => found.push(Item::Text(vec![b])),
            }
            continue;
        }
        let left = take(rest, b'-');
        let zeros = take(rest, b'0');
        let least = number(rest);
        let numbered = least.is_some();
        let most = match take(rest, b'.') {
            true => number(rest).filter(|&most| most > 0),
            false => None,
        };
        let size = Size {
            left,
            zeros,
            least: least.unwrap_or(0).min(50),
            most: most.unwrap_or(usize::MAX),
        };
        let Some((&key, tail)) = rest.split_first() else {
            return Err(ILLEGAL);
        };
        *rest = tail;
        found.push(match key {
            b'%' => Item::Text(b"%".to_vec()),
            b'=' => Item::Spread,
            b'<' => Item::Cut,
            b'(' => Item::Group(items(rest, true)?, size),
            b')' if inside => return Ok(found),
            b')' => return Err(UNBALANCED),
            b'{' => return Err(SCRIPT),
            b'#' => return Err(COLORS),
            b'*' if numbered => return Err(COLORS),
            b'*' => continue,
            key if FIELDS.contains(&key) => Item::Field(key, size),
            _ => return Err(ILLEGAL),
        });
    }
    match inside {
        true => Err(UNBALANCED),
        false => Ok(found),
    }
}
fn take(rest: &mut &[u8], sign: u8) -> bool {
    let tail = rest.strip_prefix(&[sign][..]);
    *rest = tail.unwrap_or(rest);
    tail.is_some()
}
fn number(rest: &mut &[u8]) -> Option<usize> {
    let count = rest.iter().take_while(|b| b.is_ascii_digit()).count();
    let (digits, tail) = rest.split_at(count);
    *rest = tail;
    let add = |n: usize, b: &u8| n.saturating_mul(10).saturating_add(usize::from(b - b'0'));
    (count > 0).then(|| digits.iter().fold(0, add))
}
