//! What the object tools write to a terminal. The names in a file can have control characters,
//! which would move the cursor or do worse, so all of a report goes through here.
use std::io::{Result, Write};

pub struct Screen<W> {
    pub out: W,
    /// Standard output is a terminal. Any other gets the exact bytes.
    pub terminal: bool,
    /// The report has colors of its own.
    pub colors: bool,
}

impl<W> Screen<W> {
    /// How much at the start of a text is the report's own: a newline, a tab, or a color,
    /// which reaches here in one piece.
    fn own(&self, text: &[u8]) -> usize {
        match text {
            [b'\n' | b'\t', ..] => 1,
            [0x1b, b'[', rest @ ..] if self.colors => {
                let code = |b: &u8| b.is_ascii_digit() || *b == b';';
                let digits = rest.iter().take_while(|b| code(b)).count();
                match rest.get(digits) {
                    Some(b'm') => digits + 3,
                    _ => 0,
                }
            }
            _ => 0,
        }
    }
}

impl<W: Write> Screen<W> {
    fn clean(&mut self, mut text: &[u8]) -> Result<()> {
        while !text.is_empty() {
            let own = self.own(text);
            if own > 0 {
                self.out.write_all(&text[..own])?;
                text = &text[own..];
                continue;
            }
            let special = |b: &u8| matches!(b, b'\n' | b'\t' | 0x1b);
            let end = text[1..].iter().position(special);
            let (name, rest) = text.split_at(end.map_or(text.len(), |n| n + 1));
            self.out.write_all(&bu_quote::shown(name, true))?;
            text = rest;
        }
        Ok(())
    }
}

impl<W: Write> Write for Screen<W> {
    fn write(&mut self, text: &[u8]) -> Result<usize> {
        self.write_all(text)?;
        Ok(text.len())
    }

    #[inline]
    fn write_all(&mut self, text: &[u8]) -> Result<()> {
        if self.terminal {
            self.clean(text)
        } else {
            self.out.write_all(text)
        }
    }

    fn flush(&mut self) -> Result<()> {
        self.out.flush()
    }
}

#[test]
fn a_terminal_gets_no_control_character_but_the_reports_own() {
    let write = |terminal, colors| {
        let mut screen = Screen {
            out: Vec::new(),
            terminal,
            colors,
        };
        let text = b"a\x1b[31mb\tc\x1b]0;d\x07\xc2\x9b1m\x1b[2J\n";
        screen.write_all(text).unwrap();
        String::from_utf8(screen.out).unwrap()
    };
    let (plain, end) = ("a\\033[31mb\tc", "\\033]0;d\\a\\302\\2331m\\033[2J\n");
    assert_eq!(write(true, false), format!("{plain}{end}"));
    assert_eq!(write(true, true), format!("a\x1b[31mb\tc{end}"));
    assert_eq!(write(false, false).len(), 24);
}
