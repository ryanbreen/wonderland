//! The aliases and functions of a shell, as `alias` and `declare -f` print them.
use std::io::{self, Write};

pub(crate) struct Alias<'a> {
    pub name: &'a [u8],
    pub line: &'a [u8],
    /// What follows the name.
    value: &'a [u8],
}

pub(crate) struct Function<'a> {
    name: &'a [u8],
    lines: Vec<&'a [u8]>,
}

#[derive(Default)]
pub(crate) struct Definitions<'a> {
    pub aliases: Vec<Alias<'a>>,
    functions: Vec<Function<'a>>,
}

fn is_space(b: &u8) -> bool {
    matches!(b, b' ' | b'\t')
}

impl<'a> Alias<'a> {
    /// `alias NAME='VALUE'` of Bash, or `NAME='VALUE'` of other shells.
    fn read(line: &'a [u8]) -> Option<Self> {
        let start = line.trim_ascii_start();
        let start = match start.strip_prefix(b"alias") {
            Some(rest) if rest.first().is_some_and(is_space) => rest.trim_ascii_start(),
            _ => start,
        };
        let end = start.iter().position(|b| is_space(b) || *b == b'=')?;
        let (name, value) = start.split_at(end);
        (!name.is_empty()).then_some(Self { name, line, value })
    }

    /// The first word, and the first after each `|` and `&`.
    pub(crate) fn commands(&self) -> impl Iterator<Item = &'a [u8]> {
        let value = self.value.trim_ascii_start();
        let (value, quote) = match value {
            [b'=', quote @ (b'\'' | b'"'), rest @ ..] => (rest, Some(*quote)),
            // A value without quotes is not looked into, as in the original.
            [b'=', ..] => (&b""[..], None),
            _ => (value, None),
        };
        value.split(|b| b"|&".contains(b)).filter_map(move |part| {
            let part = part.trim_ascii_start();
            let end = part.iter().position(|b| is_space(b) || Some(*b) == quote);
            let word = &part[..end.unwrap_or(part.len())];
            (!word.is_empty()).then_some(word)
        })
    }
}

impl Function<'_> {
    pub(crate) fn print(&self, start: &[u8], out: &mut impl Write) -> io::Result<()> {
        for line in &self.lines {
            out.write_all(&[start, line, b"\n"].concat())?;
        }
        Ok(())
    }
}

impl<'a> Definitions<'a> {
    pub(crate) fn read(text: &'a [u8], has_functions: bool) -> Self {
        let mut found = Self::default();
        let text = text.strip_suffix(b"\n").unwrap_or(text);
        let mut lines = text.split(|&b| b == b'\n');
        while let Some(line) = lines.next() {
            let header = line.trim_ascii_end();
            let end = line.iter().position(is_space).unwrap_or(0);
            if !has_functions || end == 0 || !line[end + 1..].starts_with(b"()") {
                found.aliases.extend(Alias::read(line));
                continue;
            }
            let mut body = vec![header];
            let mut close = if header.ends_with(b"(") { b')' } else { b'}' };
            let is_whole =
                header.ends_with(b"}") || header.ends_with(b")") && header.len() > end + 3;
            for line in lines.by_ref().take(if is_whole { 0 } else { usize::MAX }) {
                if body.len() == 1 && line.starts_with(b"(") {
                    close = b')';
                }
                body.push(line);
                if line.first() == Some(&close) {
                    break;
                }
            }
            found.functions.push(Function {
                name: &line[..end],
                lines: body,
            });
        }
        found
    }

    pub(crate) fn function(&self, name: &[u8]) -> Option<&Function<'a>> {
        self.functions.iter().find(|f| f.name == name)
    }
}
