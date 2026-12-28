//! The lines that statusline, rulerformat, and tabline make.
use crate::display::{one_row, PLAIN};
use bu_lines::status::{Item, Size};

pub(crate) enum Value {
    Text(Vec<u8>),
    Number(usize),
}

/// What an item asks for: a field, or the value of an expression.
pub(crate) enum Key<'a> {
    Field(u8),
    Value(&'a [u8]),
}

/// The width that a group at the start of a format asks for.
pub(crate) fn asked_width(items: &[Item]) -> Option<usize> {
    match items.first() {
        Some(Item::Group(_, size)) => Some(size.least).filter(|&least| least > 0),
        _ => None,
    }
}
/// The line that the format makes, in so many columns.
pub(crate) fn show(items: &[Item], columns: usize, value: &dyn Fn(&Key<'_>) -> Value) -> Vec<u8> {
    let mut line = Line::default();
    line.put(items, value);
    let cells = PLAIN.width(&line.text);
    if cells > columns {
        line.cut(columns, cells);
    } else if let Some(count) = Some(line.spreads.len()).filter(|&count| count > 0) {
        // Measured: each gets the same share, and the last one the rest.
        let share = (columns - cells) / count;
        let rest = (columns - cells) - share * (count - 1);
        for (n, &at) in line.spreads.iter().enumerate().rev() {
            let blanks = if n + 1 == count { rest } else { share };
            line.text.splice(at..at, vec![b' '; blanks]);
        }
    }
    line.text
}

/// The text of some items, and where the special ones are in it.
#[derive(Default)]
struct Line {
    text: Vec<u8>,
    /// The last item that shows is the value of a field.
    valued: bool,
    spreads: Vec<usize>,
    cut: Option<usize>,
}

impl Line {
    /// Add some items. Returns whether one of them that is no text of the format shows.
    fn put(&mut self, items: &[Item], value: &dyn Fn(&Key<'_>) -> Value) -> bool {
        let mut shows = false;
        for item in items {
            match item {
                Item::Text(text) => {
                    self.text.extend(text);
                    self.valued = false;
                }
                Item::Spread => {
                    self.spreads.push(self.text.len());
                    self.valued = false;
                }
                // Measured: the first one counts.
                Item::Cut => self.cut = self.cut.or(Some(self.text.len())),
                Item::Field(key, size) => {
                    let mut text = match value(&Key::Field(*key)) {
                        Value::Text(text) => text,
                        Value::Number(n) => digits(n, *key, *size),
                    };
                    if b"MRHWY".contains(key) && !self.valued && text.starts_with(b",") {
                        // Measured: the comma is only between the values of two fields.
                        text.remove(0);
                    }
                    self.valued |= !text.is_empty();
                    shows |= !text.is_empty();
                    self.text.extend(sized(text, *size));
                }
                Item::Value(expression, size) => {
                    if let Value::Text(text) = value(&Key::Value(expression)) {
                        self.valued |= !text.is_empty();
                        shows |= !text.is_empty();
                        self.text.extend(sized(text, *size));
                    }
                }
                Item::Group(items, size) => {
                    let start = (self.text.len(), self.spreads.len());
                    let before = self.cut;
                    let some = self.put(items, value);
                    if !some && size.least == 0 {
                        // Vim's reference manual: a group without a value has no text either.
                        self.text.truncate(start.0);
                        self.spreads.truncate(start.1);
                        continue;
                    }
                    shows |= some;
                    if self.spreads.len() == start.1 {
                        let text = self.text.split_off(start.0);
                        let old = text.len();
                        let text = sized(text, *size);
                        // A cut in the group stays with the text after it.
                        if let (None, Some(at), false) =
                            (before, self.cut, size.left && text.len() > old)
                        {
                            self.cut = Some((at + text.len()).saturating_sub(old).max(start.0));
                        }
                        self.text.extend(text);
                    }
                }
            }
        }
        shows
    }

    /// Shorten a line that has too many cells.
    fn cut(&mut self, columns: usize, cells: usize) {
        // Measured: a cut in a group that does not show keeps its column.
        let at = self.cut.unwrap_or(0).min(self.text.len());
        let from = PLAIN.width(&self.text[..at]);
        let text = std::mem::take(&mut self.text);
        if from >= columns {
            self.text = one_row(&text, 0, columns.saturating_sub(1));
            self.text.push(b'>');
            return;
        }
        self.text = one_row(&text, 0, from);
        self.text.push(b'<');
        self.text
            .extend(one_row(&text, cells + from + 1 - columns, cells));
    }
}

/// A number, or its first digits and how many more there are.
fn digits(n: usize, key: u8, size: Size) -> Vec<u8> {
    let mut text = match key {
        b'B' | b'O' => format!("{n:X}"),
        _ => n.to_string(),
    };
    if text.len() > size.most {
        let kept = size.most.saturating_sub(2);
        text = format!("{}>{}", &text[..kept], text.len() - kept);
    }
    let missing = size.least.saturating_sub(text.len());
    if size.zeros && !size.left {
        text.insert_str(0, &"0".repeat(missing));
    }
    text.into_bytes()
}

/// A text with at least and at most so many cells.
fn sized(mut text: Vec<u8>, size: Size) -> Vec<u8> {
    let cells = PLAIN.width(&text);
    if cells > size.most {
        // Measured: its end stays.
        text = one_row(&text, cells + 1 - size.most, cells);
        text.insert(0, b'<');
    } else if !text.is_empty() {
        let blanks = vec![b' '; size.least.saturating_sub(cells)];
        let at = if size.left { text.len() } else { 0 };
        text.splice(at..at, blanks);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use bu_lines::status::parse;

    #[test]
    fn a_format_makes_the_line_that_vim_shows() {
        let value = |key: &Key<'_>| match key {
            Key::Field(b'l') => Value::Number(6),
            Key::Field(b'L') => Value::Number(1_234_567),
            Key::Field(b'f') => Value::Text(b"a/f.txt".to_vec()),
            Key::Field(b'V') => Value::Text(b"-10".to_vec()),
            Key::Field(b'R') => Value::Text(b",RO".to_vec()),
            Key::Value(expression) => Value::Text(expression.to_vec()),
            _ => Value::Text(Vec::new()),
        };
        for (format, line) in [
            ("%f%=mid%=%l", "a/f.txt    mid     6"),
            ("%-9f|%3l|%03l|", "a/f.txt  |  6|006|"),
            ("%.4f|", "<txt|"),
            ("%(%m%)x%( [%M]%)y%(<%f>%)", "xy<a/f.txt>"),
            ("%5{abc}|%-5{abc}|%(<%{}>%)", "  abc|abc  |"),
            ("%.5L", "123>4"),
            ("%R%m%R|%R", "RO,RO|RO"),
            ("%5(%l%V%)|%-6(%l%V%)|", " 6-10|6-10  |"),
            ("%8(%l%=%V%)", "6                -10"),
            ("%%%*%m%%", "%%"),
            ("abc%<defghijklmnopqrstuvwxyz", "abc<klmnopqrstuvwxyz"),
            ("abcdefghijklmnopqrstuvwxyz", "<hijklmnopqrstuvwxyz"),
            ("abcdefghijklmnopqrstuvwxyz%<", "abcdefghijklmnopqrs>"),
            ("abc%<defg%<hijklmnopqrstuvwxyz", "abc<klmnopqrstuvwxyz"),
            (
                "%f%( some%<%m%)defghijklmnopqrstuvwxyz",
                "a/f.txtdefgh<tuvwxyz",
            ),
            ("%f%f%f%( some%<%m%)", "a/f.txta/f.txta/f.t>"),
            ("%.4(%f%<%)defghijklmnopqrstuvwxyz", "<txt<lmnopqrstuvwxyz"),
            (
                "abc%.4(a/f.%<%l%)defghijklmnopqrstuvwxyz",
                "abc<f.<nopqrstuvwxyz",
            ),
            (
                "abc%.4(%<%f%)defghijklmnopqrstuvwxyz",
                "abc<klmnopqrstuvwxyz",
            ),
            (
                "%12(ab%<%f%)defghijklmnopqrstuvwxyz",
                "   ab<mnopqrstuvwxyz",
            ),
            (
                "%-12(ab%<%f%)defghijklmnopqrstuvwxyz",
                "ab<jklmnopqrstuvwxyz",
            ),
            ("%.40(%f%f%f%<%)", "a/f.txta/f.txta/f.t>"),
        ] {
            let shown = parse(format.as_bytes()).map(|items| show(&items, 20, &value));
            assert_eq!(shown.as_deref(), Ok(line.as_bytes()), "{format}");
        }
        for (format, error) in [
            ("%z", "Illegal character"),
            ("a%", "Illegal character"),
            ("%(a", "Unbalanced groups"),
            ("%)", "Unbalanced groups"),
            ("%{%x%}", "Vim's script language is not here"),
        ] {
            let found = parse(format.as_bytes()).err();
            assert_eq!(found, Some(error), "{format}");
        }
    }
}
