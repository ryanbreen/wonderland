//! The formats of statusline, rulerformat, and tabline: Vim's reference manual, statusline.
use crate::{locks::Lock, Result};

pub(crate) const ILLEGAL: &str = "Illegal character";
pub(crate) const UNCLOSED: &str = "Unclosed expression sequence";
pub(crate) const UNBALANCED: &str = "Unbalanced groups";
const TOO_MANY: &str = "Too many groups in each other";
/// The items that show something of the text. Those for a quickfix list, a preview, a keymap,
/// a help file, or a file type show nothing, because there are none of these here.
const FIELDS: &[u8] = b"fFtmMrRhHwWyYqknlLcvVpPbBoOa";

pub enum Item {
    Text(Vec<u8>),
    Field(u8, Size),
    Group(Vec<Item>, Size),
    /// The value of an expression.
    Value(Vec<u8>, Size),
    /// The value of an expression, which is a format in its turn.
    Format(Vec<u8>),
    /// What comes after it is at the right end.
    Spread,
    /// A line that is too long is cut here.
    Cut,
    /// The look of what comes after it.
    Look(Mark),
}

/// The groups that a format names.
#[derive(Clone, Debug, PartialEq)]
pub enum Mark {
    /// That of the line itself.
    Usual,
    /// One of User1 to User9.
    User(u8),
    Group(Vec<u8>),
    /// The label of a tab page, or of what closes one, for the mouse. It looks as what is
    /// before it.
    Label { page: usize, closes: bool },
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
    items(&mut &format[..], 0)
}
impl crate::Editor {
    /// The items of an option that has a format, or an expression that makes one after "%!".
    pub fn format_of(&mut self, value: &[u8]) -> Result<Vec<Item>> {
        match value.strip_prefix(b"%!") {
            Some(expression) => parse(&self.text_of(expression)?),
            None => parse(value),
        }
    }
    /// Whether an option can have a format. One that an expression makes is not known yet.
    pub(crate) fn check_format(value: &[u8]) -> Result<()> {
        match value.starts_with(b"%!") {
            true => Ok(()),
            false => parse(value).map(drop),
        }
    }
}
impl crate::Editor {
    /// The items of such an option now, with the values of their expressions in the place of
    /// these.
    pub fn format_now(&mut self, option: &str) -> Result<Vec<Item>> {
        let value = self.value(option).to_vec();
        // Nothing of what the expressions do shows, but for the variables that they set.
        let place = (self.buffer.dot, self.cursor, self.went, self.view);
        let state = (self.typed, self.moved, self.jumped, self.loaded);
        let (starts, note) = (self.starts, std::mem::take(&mut self.note));
        let (redrawn, asker) = (self.redrawn, self.asker.take());
        let keys = self.keys_to_type.len();
        // Commands that copy or search set these.
        let marks = b"[]'".map(|key| (key, self.buffer.mark_of(key)));
        let span = self.buffer.spanned();
        let items = self.locked(Lock::Drawing, |editor| {
            let items = editor.format_of(&value)?;
            editor.filled(items, 0)
        });
        self.keys_to_type.truncate(keys);
        for (key, mark) in marks {
            self.buffer.put_mark(key, mark);
        }
        self.buffer.work_again(span);
        (self.redrawn, self.asker) = (redrawn, asker);
        (self.starts, self.note) = (starts, note);
        (self.typed, self.moved, self.jumped, self.loaded) = state;
        (self.buffer.dot, self.cursor, self.went, self.view) = place;
        items
    }
    fn filled(&mut self, items: Vec<Item>, depth: usize) -> Result<Vec<Item>> {
        let mut all = Vec::with_capacity(items.len());
        for item in items {
            self.checkpoint()?;
            match item {
                Item::Value(expression, size) => {
                    all.push(Item::Value(self.text_of(&expression)?, size));
                }
                // The value can have expressions in it too.
                Item::Format(expression) if depth < DEEPEST => {
                    let items = parse(&self.text_of(&expression)?)?;
                    all.extend(self.filled(items, depth + 1)?);
                }
                Item::Format(_) => {}
                Item::Group(items, size) => all.push(Item::Group(self.filled(items, depth)?, size)),
                other => all.push(other),
            }
        }
        Ok(all)
    }
    /// Empty an option whose format is wrong, so that it is not wrong again each time.
    pub fn drop_format(&mut self, option: &str) {
        let _ = self.set_value(option.as_bytes(), &super::value::Value::Text(Vec::new()));
    }
}
/// How many formats can come out of each other.
const DEEPEST: usize = 10;

/// How many groups can be in each other.
const MOST_GROUPS: usize = 100;

/// Read items to the end, or in a group, to the end of that.
fn items(rest: &mut &[u8], groups: usize) -> Result<Vec<Item>> {
    if groups > MOST_GROUPS {
        return Err(TOO_MANY);
    }
    let inside = groups > 0;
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
            b'(' => Item::Group(items(rest, groups + 1)?, size),
            b')' if inside => return Ok(found),
            b')' => return Err(UNBALANCED),
            // One whose value is another format, and one that is a call of a function.
            b'{' if rest.starts_with(b"%") => {
                let tail = &rest[1..];
                let mut parts = tail.windows(2);
                let Some(end) = parts.position(|part| part == b"%}") else {
                    // Measured: in %{%} the bracket is one too many.
                    return Err(if tail == b"}" { ILLEGAL } else { UNCLOSED });
                };
                let expression = tail[..end].to_vec();
                *rest = &tail[end + 2..];
                Item::Format(expression)
            }
            b'{' => {
                let end = rest.iter().position(|&b| b == b'}').ok_or(UNCLOSED)?;
                let expression = rest[..end].to_vec();
                *rest = &rest[end + 1..];
                Item::Value(expression, size)
            }
            b'#' => {
                let end = rest.iter().position(|&b| b == b'#');
                let Some(end) = end else {
                    // Measured: a name without an end takes the rest.
                    *rest = &[];
                    found.push(Item::Text(Vec::new()));
                    continue;
                };
                let name = rest[..end].to_vec();
                *rest = &rest[end + 1..];
                Item::Look(Mark::Group(name))
            }
            b'*' => Item::Look(match least.unwrap_or(0) {
                0 => Mark::Usual,
                n => Mark::User(if n > 9 { 1 } else { n as u8 }),
            }),
            b'T' | b'X' => Item::Look(Mark::Label {
                page: least.unwrap_or(0),
                closes: key == b'X',
            }),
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
