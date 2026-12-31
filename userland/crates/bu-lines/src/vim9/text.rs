//! How Vim9 script reads its text: Vim's reference manual, vim9.txt, vim9-line-continuation and
//! vim9-comments. An expression goes on in the next line inside of brackets, after an operator,
//! and where that line starts with one.
use super::{code::Place, compile::Compiler};
use crate::{functions::WHOLE, Result};

pub(crate) fn is_blank(b: &u8) -> bool {
    matches!(b, b' ' | b'\t')
}
pub(crate) fn is_word(b: &u8) -> bool {
    b.is_ascii_alphanumeric() || *b == b'_'
}
/// How many bytes of a text are parts of a name.
pub(crate) fn word_length(s: &[u8]) -> usize {
    s.iter().take_while(|b| is_word(b)).count()
}
/// Whether a text starts with a word that ends there.
pub(crate) fn starts_word(s: &[u8], word: &[u8]) -> bool {
    s.strip_prefix(word)
        .is_some_and(|rest| !rest.first().is_some_and(is_word))
}
pub(crate) fn blanks(s: &[u8]) -> usize {
    s.iter().take_while(|b| is_blank(b)).count()
}
/// Whether a line has nothing more than a comment. Without a blank in front of it, a # is none.
fn is_over(s: &[u8], col: usize) -> bool {
    match s.get(col..).unwrap_or_default() {
        [] => true,
        [b'#', ..] => col == 0 || is_blank(&s[col - 1]),
        _ => false,
    }
}

impl Compiler<'_> {
    pub(super) fn line(&self) -> &[u8] {
        self.lines.get(self.at.row).map_or(b"", |(_, line)| line)
    }
    pub(super) fn rest(&self) -> &[u8] {
        self.line().get(self.at.col..).unwrap_or_default()
    }
    pub(super) fn text_at(&self, at: Place) -> &[u8] {
        let line = self.lines.get(at.row).map_or(&b""[..], |(_, line)| line);
        line.get(at.col..).unwrap_or_default()
    }
    /// The number that a line has for its script.
    pub(super) fn number_at(&self, row: usize) -> usize {
        let last = self.lines.last().map_or(1, |(number, _)| number + 1);
        self.lines.get(row).map_or(last, |(number, _)| *number)
    }
    /// The number that messages have for a line: in a function it counts from there.
    pub(super) fn row_of(&self, row: usize) -> u32 {
        let from = self.first_row.unwrap_or(0);
        (self.number_at(row).saturating_sub(from)) as u32
    }
    pub(super) fn starts(&self, sign: &[u8]) -> bool {
        self.rest().starts_with(sign)
    }
    pub(super) fn go(&mut self, count: usize) {
        self.at.col += count;
    }
    /// Read a sign if it is right here.
    pub(super) fn reads(&mut self, sign: &[u8]) -> bool {
        let there = self.starts(sign);
        if there {
            self.go(sign.len());
        }
        there
    }
    pub(super) fn blanks(&mut self) -> usize {
        let count = blanks(self.rest());
        self.go(count);
        count
    }
    /// Whether nothing but a comment is left of the line.
    pub(super) fn is_over(&self) -> bool {
        is_over(self.line(), self.at.col)
    }
    /// The place of the next text, on this line or a later one.
    fn after_space(&self, mut at: Place) -> Place {
        while let Some((_, line)) = self.lines.get(at.row) {
            at.col += blanks(line.get(at.col..).unwrap_or_default());
            if !is_over(line, at.col) || at.row + 1 >= self.lines.len() || at.row >= self.last_row {
                break;
            }
            at = Place {
                row: at.row + 1,
                col: 0,
            };
        }
        at
    }
    /// Go to the next text inside of brackets, also over the ends of lines.
    pub(super) fn space(&mut self) {
        self.at = self.after_space(self.at);
    }
    /// Go to the text that an operator is in front of.
    pub(super) fn operand(&mut self) -> Result<()> {
        self.space();
        self.grow()
    }
    /// Where the next operator would be: on this line, or at the start of the next one.
    pub(super) fn ahead(&self) -> Place {
        let mut here = self.at;
        here.col += blanks(self.rest());
        match is_over(self.line(), here.col) {
            true => self.after_space(here),
            false => here,
        }
    }
    /// The word that starts here.
    pub(super) fn word(&self) -> &[u8] {
        let rest = self.rest();
        &rest[..word_length(rest)]
    }
    /// All that is left of the line, for a message.
    pub(super) fn shown(&self, at: Place) -> String {
        String::from_utf8_lossy(self.text_at(at)).into_owned()
    }
    pub(super) fn fail<T>(&mut self, text: impl Into<String>) -> Result<T> {
        self.editor.detail = text.into().into_bytes();
        Err(WHOLE)
    }
    /// Fail with a message that ends with what is left of the line.
    pub(super) fn fail_here<T>(&mut self, text: &str) -> Result<T> {
        let shown = self.shown(self.at);
        self.fail(format!("{text}{shown}"))
    }
    /// Fail unless a blank or the end of the line comes next, after a sign that was just read.
    pub(super) fn blank_after(&mut self, sign: &str) -> Result<()> {
        if self.rest().first().is_none_or(is_blank) {
            return Ok(());
        }
        let shown = self.shown(self.at);
        self.fail(format!(
            "E1069: White space required after '{sign}': {sign}{shown}"
        ))
    }
    /// Fail if the operator at a place has no blanks around it.
    pub(super) fn blanks_around(&mut self, at: Place, sign: &str) -> Result<()> {
        let line = self.lines.get(at.row).map_or(&b""[..], |(_, line)| line);
        let before = at.col == 0 || line.get(at.col - 1).is_some_and(is_blank);
        let after = line.get(at.col + sign.len()).is_none_or(is_blank);
        if before && after {
            return Ok(());
        }
        let shown = self.shown(at);
        self.fail(format!(
            "E1004: White space required before and after '{sign}' at \"{shown}\""
        ))
    }
    /// Go behind the bracket that closes the one here, over texts and lines. False if there is
    /// none.
    pub(super) fn over_brackets(&mut self) -> bool {
        let mut depth = 0usize;
        loop {
            self.space();
            let rest = self.rest();
            let Some(&b) = rest.first() else {
                return false;
            };
            match b {
                b'(' | b'[' | b'{' => depth += 1,
                b')' | b']' | b'}' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        self.go(1);
                        return true;
                    }
                }
                b'\'' | b'"' => {
                    let count = text_length(rest);
                    self.go(count.max(1));
                    continue;
                }
                _ => {}
            }
            self.go(1);
        }
    }
}

/// How long the text in quotation marks is that starts here, or 0 if it has no end.
pub(crate) fn text_length(s: &[u8]) -> usize {
    let quote = s[0];
    let mut at = 1;
    while at < s.len() {
        match s[at] {
            b'\\' if quote == b'"' => at += 1,
            b if b == quote => {
                if quote == b'\'' && s.get(at + 1) == Some(&quote) {
                    at += 1;
                } else {
                    return at + 1;
                }
            }
            _ => {}
        }
        at += 1;
    }
    0
}
