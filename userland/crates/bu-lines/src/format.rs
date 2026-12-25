//! How a file ends its lines: Vim's reference manual, fileformat, fileformats, and ++opt.
//! In the editor every line ends with a newline, and the text has none.
use super::{Editor, Result};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) enum Format {
    /// A newline.
    #[default]
    Unix,
    /// A carriage return and a newline.
    Dos,
    /// A carriage return.
    Mac,
}

const NO_CARRIAGE_RETURN: &str = "[CR missing]";

impl Format {
    pub(crate) fn from_name(name: &[u8]) -> Option<Self> {
        match name {
            b"unix" => Some(Self::Unix),
            b"dos" => Some(Self::Dos),
            b"mac" => Some(Self::Mac),
            _ => None,
        }
    }
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Unix => "unix",
            Self::Dos => "dos",
            Self::Mac => "mac",
        }
    }
    /// What Vim says of a file in the format.
    pub(crate) fn flag(self) -> &'static str {
        match self {
            Self::Unix => "",
            Self::Dos => "[dos]",
            Self::Mac => "[mac]",
        }
    }
    /// How many bytes end a line.
    pub(crate) fn end(self) -> usize {
        1 + usize::from(self == Self::Dos)
    }

    /// The format of a text, out of those that it can have.
    fn of(data: &[u8], known: &[Self]) -> Option<Self> {
        let first = data.iter().position(|&b| b == b'\n');
        // Most files say with their first line that no carriage return belongs to an end.
        let starts = first.is_some_and(|at| data[..at].ends_with(b"\r"));
        let pairs = || {
            let mut lines = data.split(|&b| b == b'\n');
            // What comes after the last newline has no end.
            let _ = lines.next_back();
            lines.all(|line| line.ends_with(b"\r"))
        };
        if starts && known.contains(&Self::Dos) && pairs() {
            return Some(Self::Dos);
        }
        let mac = known.contains(&Self::Mac);
        if first.is_some() && known.contains(&Self::Unix) {
            let some = &data[..data.len().min(8192)];
            let count = |end| some.iter().filter(|&&b| b == end).count();
            let early = mac && data[..first.unwrap_or(0)].contains(&b'\r');
            return Some(match early && !starts && count(b'\r') > count(b'\n') {
                true => Self::Mac,
                false => Self::Unix,
            });
        }
        if mac && data.contains(&b'\r') {
            return Some(Self::Mac);
        }
        known.first().copied()
    }

    /// Turn what a file has into text. Returns whether a line did not end as it should.
    fn decode(self, data: &mut Vec<u8>) -> bool {
        match self {
            Self::Unix => false,
            Self::Dos => {
                // Vim's reference manual, file-read: Ctrl-Z at the end is not text.
                if data.last() == Some(&26) {
                    data.pop();
                }
                let ends = data.iter().filter(|&&b| b == b'\n').count();
                let before = data.len();
                strip_crlf(data);
                before - data.len() < ends
            }
            Self::Mac => {
                swap(data);
                false
            }
        }
    }

    /// Turn text into what the file gets.
    pub(crate) fn encode(self, text: Vec<u8>) -> Vec<u8> {
        match self {
            Self::Unix => text,
            Self::Dos => {
                let ends = text.iter().filter(|&&b| b == b'\n').count();
                let mut data = Vec::with_capacity(text.len() + ends);
                for line in text.split_inclusive(|&b| b == b'\n') {
                    match line.strip_suffix(b"\n") {
                        Some(line) => {
                            data.extend_from_slice(line);
                            data.extend_from_slice(b"\r\n");
                        }
                        None => data.extend_from_slice(line),
                    }
                }
                data
            }
            Self::Mac => {
                let mut data = text;
                swap(&mut data);
                data
            }
        }
    }
}

/// Where a carriage return ends a line, a newline is text, and has the other's place.
fn swap(data: &mut [u8]) {
    for b in data {
        *b = match *b {
            b'\r' => b'\n',
            b'\n' => b'\r',
            b => b,
        };
    }
}

pub(crate) fn strip_crlf(data: &mut Vec<u8>) {
    let mut end = 0;
    for i in 0..data.len() {
        if data[i] != b'\r' || data.get(i + 1) != Some(&b'\n') {
            data[end] = data[i];
            end += 1;
        }
    }
    data.truncate(end);
}

/// The formats that a list names, or nothing if it has another name.
pub(crate) fn formats(list: &[u8]) -> Option<Vec<Format>> {
    let names = list.split(|&b| b == b',').filter(|name| !name.is_empty());
    names.map(Format::from_name).collect()
}

impl Editor {
    /// Read the arguments with ++ in front of a file's name.
    pub(crate) fn file_options(&mut self, s: &mut &[u8]) -> Result<()> {
        while let Some(rest) = s.strip_prefix(b"++") {
            let end = rest.iter().take_while(|b| !b.is_ascii_whitespace()).count();
            let (option, tail) = rest.split_at(end);
            let name = option.split(|&b| b == b'=').next().unwrap_or_default();
            let value = option.get(name.len() + 1..);
            match (name, value) {
                (b"ff" | b"fileformat", Some(value)) => {
                    let format = Format::from_name(value).ok_or("Invalid argument")?;
                    self.forced = Some(format);
                }
                (b"enc" | b"encoding", Some(b"utf-8" | b"utf8")) => {}
                (b"enc" | b"encoding" | b"bad", Some(_))
                | (b"bin" | b"binary" | b"nobin" | b"nobinary" | b"edit", None) => {
                    return Err("Of the arguments with ++ only ++ff is here");
                }
                _ => return Err("Invalid argument"),
            }
            *s = tail.trim_ascii_start();
        }
        Ok(())
    }

    /// The format of a new text that no file has: the first one of fileformats, or without
    /// any the one that :setglobal gives.
    pub(crate) fn fresh_format(&self) -> Format {
        let known = formats(self.value("fileformats")).unwrap_or_default();
        let first = known.first().copied();
        first.unwrap_or_else(|| self.settings.fresh_format())
    }

    /// Turn what was read into text. A text of its own has the format from then on, and one
    /// that comes into another has only its own ends. Returns the format, and what Vim says.
    pub(crate) fn decode(&mut self, data: &mut Vec<u8>, whole: bool) -> (Format, &'static str) {
        let known = formats(self.value("fileformats")).unwrap_or_default();
        let format = match (self.forced, &known[..]) {
            (Some(format), _) | (None, &[format]) => format,
            (None, []) if whole => self.fresh_format(),
            (None, []) => self.buffer.format,
            (None, known) => Format::of(data, known).unwrap_or_default(),
        };
        let missing = format.decode(data);
        (format, if missing { NO_CARRIAGE_RETURN } else { "" })
    }
    /// Turn the output of a command into text. Measured: carriage returns go away where each
    /// line has one. A text whose lines end with one gives commands such lines, and so it
    /// takes them too: what a command leaves alone comes back as it was.
    pub(crate) fn decode_output(&self, data: &mut Vec<u8>) {
        let returns = data.iter().filter(|&&b| b == b'\r').count();
        let format = match Format::of(data, &[Format::Unix, Format::Dos]) {
            Some(Format::Dos) if self.buffer.format != Format::Mac => Format::Dos,
            // Each carriage return is in front of a newline.
            Some(Format::Dos) if data.iter().filter(|&&b| b == b'\n').count() == returns => {
                Format::Dos
            }
            _ if self.buffer.format == Format::Mac && returns > 0 => {
                // Such as sort, which ends a text that has no newline at its end with one.
                if data.ends_with(b"\r\n") {
                    data.pop();
                }
                Format::Mac
            }
            _ => Format::Unix,
        };
        format.decode(data);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_are_told_as_the_manual_says() {
        use Format::*;
        let all = [Unix, Dos, Mac];
        for (data, known, format) in [
            (&b"a\r\nb\r\n"[..], &all[..2], Dos),
            (b"a\r\nb", &all[..2], Dos),
            (b"a\r\nb\n", &all[..2], Unix),
            (b"a\nb\r\n", &all[..2], Unix),
            (b"a\rb\r", &all[..2], Unix),
            (b"a\rb\r", &all, Mac),
            (b"a\rb\rc\nd", &all, Mac),
            (b"a\r\nb\rc\nd", &all, Unix),
            (b"a", &[Dos, Unix], Dos),
            (b"a\n", &[Dos, Unix], Unix),
        ] {
            assert_eq!(Format::of(data, known), Some(format), "{data:?}");
        }
    }

    #[test]
    fn a_command_gives_lines_back_as_it_got_them() {
        let mut editor = Editor::default();
        for (format, output, text) in [
            (Format::Mac, &b"a\nb\rc\n\r"[..], &b"a\rb\nc\r\n"[..]),
            // A file of the format dos, opened as one of the format mac.
            (Format::Mac, b"a\r\nb\r\n\r", b"a\n\rb\n\r\n"),
            (Format::Mac, b"a\rb\r\n", b"a\nb\n"),
            (Format::Mac, b"a\nb\n", b"a\nb\n"),
            (Format::Mac, b"a\r\nb\r\n", b"a\nb\n"),
            (Format::Dos, b"a\r\nb\r\n", b"a\nb\n"),
            (Format::Unix, b"a\r\nb\n", b"a\r\nb\n"),
        ] {
            editor.buffer.format = format;
            let mut data = output.to_vec();
            editor.decode_output(&mut data);
            assert_eq!(data, text, "{output:?}");
        }
    }
}
