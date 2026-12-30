//! What dialog writes for the script that called it.
use crate::{
    inputs::Form,
    lists::{Build, List, Row},
    options::{Code, Common, Flag, Kind, Print},
    text::{Line, Text},
    view::End,
};
use bu_boxes::{Area, Key};

pub struct Answer {
    pub text: Vec<u8>,
    /// What stands between the answers of two boxes.
    separator: Vec<u8>,
    boxes: usize,
}

/// A word for a shell, in quotes if it needs them.
fn quoted(word: &[u8], single: bool) -> Vec<u8> {
    const SPECIAL: &[u8] = b" \t\n\\\"`$|&;<>()*?[]{}#~^";
    let is_special = |b: &u8| SPECIAL.contains(b);
    let needs = match single {
        true => |b: &u8| *b != b'"' && SPECIAL.contains(b) || *b == b'\'',
        false => |b: &u8| SPECIAL.contains(b),
    };
    if !word.is_empty() && !word.iter().any(needs) {
        return word.to_vec();
    }
    let quote = if single { b'\'' } else { b'"' };
    let mut new = vec![quote];
    for byte in word {
        let escaped = match single {
            true => matches!(byte, b'\'' | b'\\'),
            false => is_special(byte) && !byte.is_ascii_whitespace(),
        };
        if escaped {
            new.push(b'\\');
        }
        new.push(*byte);
    }
    new.push(quote);
    new
}

impl Answer {
    pub fn new(separator: Vec<u8>) -> Self {
        Self {
            text: Vec::new(),
            separator,
            boxes: 0,
        }
    }

    fn next_box(&mut self) {
        if self.boxes > 0 {
            self.text.extend(&self.separator);
        }
        self.boxes += 1;
    }

    pub fn size(&mut self, area: Area) {
        self.text
            .extend(format!("Size: {}, {}\n", area.rows, area.columns).bytes());
    }

    /// The answer of a box that has one text. Nothing is written for Cancel and Escape.
    pub fn line(&mut self, _: &Common, end: End, line: &[u8]) {
        self.next_box();
        if has_answer(end) {
            self.text.extend(line);
        }
    }

    fn word(common: &Common, kind: Kind, word: &[u8]) -> Vec<u8> {
        match kind {
            Kind::Checklist | Kind::BuildList if !common.is(Flag::SeparateOutput) => {
                quoted(word, common.is(Flag::SingleQuoted))
            }
            Kind::Checklist | Kind::BuildList => word.to_vec(),
            _ if common.is(Flag::Quoted) => quoted(word, common.is(Flag::SingleQuoted)),
            _ => word.to_vec(),
        }
    }

    /// The tags of the rows that are chosen.
    fn tags<'a>(&mut self, common: &Common, kind: Kind, rows: impl Iterator<Item = &'a Row>) {
        let separator = common.separator.as_deref();
        for (i, row) in rows.enumerate() {
            let word = Self::word(common, kind, &row.tag);
            if common.is(Flag::SeparateOutput) {
                self.text.extend(word);
                self.text.extend(separator.unwrap_or(b"\n"));
                continue;
            }
            match separator {
                // It stands before each of them, as in the reference.
                Some(separator) => self.text.extend(separator),
                None if i > 0 => self.text.push(b' '),
                None => {}
            }
            self.text.extend(word);
        }
    }

    /// `HELP`, and the row it is asked for.
    fn help(&mut self, common: &Common, kind: Kind, tag: &[u8], help: &[u8]) {
        let is_text = common.is(Flag::ItemHelp) && !common.is(Flag::HelpTags);
        let word = Self::word(common, kind, if is_text { help } else { tag });
        self.text.extend(b"HELP ");
        self.text.extend(word);
    }

    pub fn list(&mut self, common: &Common, kind: Kind, end: End, list: &List) {
        self.next_box();
        if !has_answer(end) {
            return;
        }
        let Some(row) = list.rows.get(list.at) else {
            return;
        };
        let is_menu = matches!(kind, Kind::Menu | Kind::InputMenu);
        let chosen = list.rows.iter().filter(|r| r.on);
        if end == End::Button(Code::Help) {
            self.help(common, kind, &row.tag, &row.help);
            if common.is(Flag::HelpStatus) && !is_menu {
                self.text.push(b' ');
                self.tags(common, kind, chosen);
            }
            return;
        }
        if list.was_renamed {
            self.text
                .extend([b"RENAMED ", &row.tag[..], b" ", &row.item].concat());
            return;
        }
        match kind {
            Kind::Checklist => self.tags(common, kind, chosen),
            _ if is_menu => self.text.extend(Self::word(common, kind, &row.tag)),
            _ => {
                for row in chosen {
                    self.text.extend(Self::word(common, kind, &row.tag));
                }
            }
        }
    }

    pub fn build(&mut self, common: &Common, end: End, build: &Build) {
        self.next_box();
        if !has_answer(end) {
            return;
        }
        if end == End::Button(Code::Help) {
            if let Some(row) = build.current() {
                self.help(common, Kind::BuildList, &row.tag, &row.help);
            }
            if !common.is(Flag::HelpStatus) {
                return;
            }
            self.text.push(b' ');
        }
        self.tags(common, Kind::BuildList, build.chosen());
    }

    pub fn form(&mut self, common: &Common, end: End, form: &Form) {
        self.next_box();
        if !has_answer(end) {
            return;
        }
        let separator = common.separator.as_deref().unwrap_or(b"\n");
        if end == End::Button(Code::Help) {
            if let Some(entry) = form.current() {
                self.help(common, Kind::Form, Form::label(entry), &entry.help);
            }
            if !common.is(Flag::HelpStatus) {
                return;
            }
            self.text.extend(separator);
        }
        for entry in form.entries.iter().filter(|e| e.told) {
            self.text
                .extend(Self::word(common, Kind::Form, &entry.field.bytes()));
            self.text.extend(separator);
        }
    }

    pub fn last_key(&mut self, key: Option<&Key>) {
        if let Some(number) = key.and_then(number_of) {
            self.text.extend(format!("{number} ").bytes());
        }
    }
}

/// Extra and Help have an answer as OK has.
fn has_answer(end: End) -> bool {
    matches!(end, End::Button(code) if code != Code::Cancel)
}

/// The number that a key has for `--last-key`.
fn number_of(key: &Key) -> Option<u16> {
    Some(match key {
        Key::Byte(byte) => u16::from(*byte),
        Key::Enter => 10,
        Key::Escape => 27,
        Key::Down => 258,
        Key::Up => 259,
        Key::Left => 260,
        Key::Right => 261,
        Key::Home => 262,
        Key::Backspace => 263,
        Key::Function(n) => 264 + u16::from(*n),
        Key::Delete => 330,
        Key::Insert => 331,
        Key::PageDown => 338,
        Key::PageUp => 339,
        Key::End => 360,
        Key::Modified(tab, 1) if **tab == Key::Byte(b'\t') => 353,
        _ => return None,
    })
}

/// What `--print-...` writes, on a screen of so many rows and columns.
pub fn print(print: &Print, (rows, columns): (usize, usize)) -> Vec<u8> {
    match print {
        Print::MaxSize => format!("MaxSize: {rows}, {columns}\n").into_bytes(),
        Print::Version => format!("Version: {}\n", env!("CARGO_PKG_VERSION")).into_bytes(),
        Print::Text(text, _, width, only_size, common) => {
            let text = Text::new(text, common);
            let columns = columns.saturating_sub(4).max(1);
            let (all, word) = text.measure();
            let width = match usize::try_from(*width) {
                Ok(0) => (all * common.aspect).isqrt().max(10).max(word),
                Ok(width) => width,
                Err(_) => columns,
            };
            let lines = text.wrap(width.min(columns));
            if *only_size {
                let widest = lines.iter().map(Line::width).max().unwrap_or(0);
                return format!("{} {widest}\n", lines.len()).into_bytes();
            }
            let lines = lines.iter().map(|line| [line.text(), "\n"].concat());
            lines.collect::<String>().into_bytes()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_quoted_when_a_shell_needs_it() {
        for (word, double, single) in [
            ("a", "a", "a"),
            ("", "\"\"", "''"),
            ("a\"b", "\"a\\\"b\"", "a\"b"),
            ("c'd", "c'd", "'c\\'d'"),
            ("$x", "\"\\$x\"", "'$x'"),
            ("\\y", "\"\\\\y\"", "'\\\\y'"),
            ("e f", "\"e f\"", "'e f'"),
        ] {
            assert_eq!(quoted(word.as_bytes(), false), double.as_bytes());
            assert_eq!(quoted(word.as_bytes(), true), single.as_bytes());
        }
    }
}
