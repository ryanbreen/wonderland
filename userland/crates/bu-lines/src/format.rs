//! How a file holds its text: Vim's reference manual, fileformat, fileformats, endofline,
//! binary, and ++opt. In the editor every line ends with a newline, and the text has none.
use super::{
    encoding::{encodings, repair, Bad, Encoding},
    Editor, Result,
};

/// All that a file has beside the characters of its lines.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Form {
    pub ends: Format,
    /// The last line has no end.
    pub open: bool,
    /// A mark of the encoding is in front of the text.
    pub mark: bool,
    pub encoding: Encoding,
}

impl Form {
    /// Turn text into what the file gets. The error is the line that does not fit.
    pub(crate) fn encode(self, text: Vec<u8>) -> std::result::Result<Vec<u8>, usize> {
        let text = self.ends.encode(text);
        let mark = match self.mark {
            true => self.encoding.mark(),
            false => Vec::new(),
        };
        let data = match self.encoding.converts() {
            true => self.encoding.encode(&text)?,
            false => text,
        };
        Ok(match mark.is_empty() {
            true => data,
            false => [mark, data].concat(),
        })
    }

    /// Turn what a file has into text, where the form of the file is known.
    pub(crate) fn text(self, mut data: Vec<u8>) -> Option<Vec<u8>> {
        if self.mark {
            let mark = self.encoding.mark().len();
            data.drain(..mark.min(data.len()));
        }
        if self.encoding.converts() {
            data = self.encoding.decode(&data)?;
        }
        self.ends.decode(&mut data);
        Some(data)
    }

    /// The form as a line, for a copy that keeps the text.
    pub(crate) fn line(self) -> String {
        let (end, mark) = (["eol", "noeol"], ["nobomb", "bomb"]);
        let (end, mark) = (end[usize::from(self.open)], mark[usize::from(self.mark)]);
        let (ends, encoding) = (self.ends.name(), self.encoding.name());
        format!("{ends},{encoding},{end},{mark}\n")
    }
    pub(crate) fn from_line(line: &[u8]) -> Option<Self> {
        let parts: Vec<_> = line.split(|&b| b == b',').collect();
        let [ends, encoding, end, mark] = parts[..] else {
            return None;
        };
        Some(Self {
            ends: Format::from_name(ends)?,
            encoding: Encoding::from_name(encoding)?,
            open: end == b"noeol",
            mark: mark == b"bomb",
        })
    }
}

/// What the arguments with ++ ask for, instead of what the options say.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Forced {
    pub ends: Option<Format>,
    pub encoding: Option<Encoding>,
    pub binary: Option<bool>,
    /// The file is read as one to edit, which only :r does not do anyway.
    pub edit: bool,
    bad: Bad,
}

impl super::Editor {
    /// What a command says of the format of a file, as v:cmdarg has it.
    pub(crate) fn forced_text(&self) -> Vec<u8> {
        let forced = &self.forced;
        let mut text = Vec::new();
        match forced.binary {
            Some(true) => text.extend_from_slice(b" ++bin"),
            Some(false) => text.extend_from_slice(b" ++nobin"),
            None => {}
        }
        if let Some(ends) = forced.ends {
            text.extend_from_slice(b" ++ff=");
            text.extend_from_slice(ends.name().as_bytes());
        }
        if let Some(encoding) = forced.encoding {
            text.extend_from_slice(b" ++enc=");
            text.extend_from_slice(encoding.name().as_bytes());
        }
        if forced.edit {
            text.extend_from_slice(b" ++edit");
        }
        text
    }
}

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

pub(crate) const NO_ENCODING: &str = "This encoding is not here";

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
                    self.forced.ends = Some(format);
                }
                (b"enc" | b"encoding", Some(value)) => {
                    let known = Encoding::from_name(value);
                    let known = known.ok_or_else(|| self.blame(value, NO_ENCODING))?;
                    self.forced.encoding = Some(known);
                }
                (b"bad", Some(value)) => {
                    self.forced.bad = match value {
                        b"keep" => Bad::Keep,
                        b"drop" => Bad::Drop,
                        &[b] if b < 128 => Bad::Put(b),
                        _ => return Err("Invalid argument"),
                    }
                }
                (b"bin" | b"binary", None) => self.forced.binary = Some(true),
                (b"nobin" | b"nobinary", None) => self.forced.binary = Some(false),
                (b"edit", None) => self.forced.edit = true,
                _ => return Err("Invalid argument"),
            }
            *s = tail.trim_ascii_start();
        }
        Ok(())
    }

    /// The format of a new text that no file has: the first one of fileformats, or without
    /// any the one that :setglobal gives.
    pub(crate) fn fresh_form(&self) -> Form {
        let known = formats(self.value("fileformats")).unwrap_or_default();
        let mut form = self.settings.fresh_form();
        form.ends = known.first().copied().unwrap_or(form.ends);
        form
    }
    /// Whether what a command reads or writes is the bytes of the file.
    pub(crate) fn binary(&self) -> bool {
        self.forced.binary.unwrap_or_else(|| self.flag("binary"))
    }

    /// Whether a file is read as the bytes that it has. With binary a text is written like that,
    /// so nothing else, neither ++ff= nor what an earlier text of the file had, may take a byte
    /// from it or turn one into another.
    fn takes_bytes(&self, data: &[u8], whole: bool) -> bool {
        whole && !data.is_empty() && self.binary()
    }

    /// Turn what was read into text. A text of its own has the form from then on, and one
    /// that comes into another has only its own. Returns the form, what Vim says, the size,
    /// which counts the characters as the editor has them, and whether bytes that are no
    /// characters went away.
    pub(crate) fn decode(
        &mut self,
        data: &mut Vec<u8>,
        whole: bool,
    ) -> (Form, String, usize, bool) {
        let mut form = Form::default();
        let line = match self.takes_bytes(data, whole) {
            true => None,
            false => self.decode_characters(data, &mut form),
        };
        let mark = if form.mark {
            form.encoding.mark().len()
        } else {
            0
        };
        let size = mark + data.len();
        let known = formats(self.value("fileformats")).unwrap_or_default();
        form.ends = match (self.forced.ends, &known[..]) {
            _ if self.takes_bytes(data, whole) => Format::Unix,
            (Some(ends), _) => ends,
            _ if self.binary() => Format::Unix,
            (None, &[ends]) => ends,
            (None, []) if whole => self.fresh_form().ends,
            (None, []) => self.buffer.form.ends,
            (None, known) => Format::of(data, known).unwrap_or_default(),
        };
        // With binary Ctrl-Z is text as well.
        let end = data.last().copied().filter(|&b| b == 26 && self.binary());
        let missing = form.ends.decode(data);
        if end.is_some() && data.last() != Some(&26) {
            data.push(26);
        }
        form.open = !data.is_empty() && !data.ends_with(b"\n");
        let mut flags = String::new();
        if missing {
            flags += NO_CARRIAGE_RETURN;
        } else if form.open {
            flags += "[noeol]";
        }
        match line {
            Some(line) => flags += &format!("[ILLEGAL BYTE in line {line}]"),
            None if form.encoding.converts() => flags += "[converted]",
            None => {}
        }
        if size > 0 {
            flags += form.ends.flag();
        }
        let lossy = line.is_some() && self.forced.bad != Bad::Keep;
        (form, flags, size, lossy)
    }
    /// Turn the characters of a file into UTF-8. Returns the line of the first byte that is
    /// none.
    fn decode_characters(&mut self, data: &mut Vec<u8>, form: &mut Form) -> Option<usize> {
        let known = match self.forced.encoding {
            Some(encoding) => vec![Some(encoding)],
            None if self.binary() => return None,
            None => encodings(self.value("fileencodings")).unwrap_or_default(),
        };
        let marked = Encoding::marked(data);
        for encoding in known {
            let (encoding, mark) = match (encoding, marked) {
                (None, None) => continue,
                (None, Some(marked)) => marked,
                // Asking for an encoding takes the mark of its own away.
                (Some(encoding), Some((other, mark))) if encoding == other => (encoding, mark),
                (Some(encoding), _) => (encoding, 0),
            };
            let text = encoding.decode(&data[mark..]);
            let fits = match encoding.converts() {
                true => text.is_some(),
                false => std::str::from_utf8(&data[mark..]).is_ok(),
            };
            if !fits {
                continue;
            }
            *form = Form {
                encoding,
                mark: mark > 0,
                ..*form
            };
            match text {
                Some(text) => *data = text,
                None => drop(data.drain(..mark)),
            }
            return None;
        }
        form.encoding = self.forced.encoding.unwrap_or_default();
        if form.encoding.converts() {
            // Such as half of a character at the end: its bytes are all there is.
            form.encoding = Encoding::Plain;
        }
        repair(data, self.forced.bad)
    }
    /// Turn the output of a command into text. Measured: carriage returns go away where each
    /// line has one. A text whose lines end with one gives commands such lines, and so it
    /// takes them too: what a command leaves alone comes back as it was. So does a mark at the
    /// start if the command got one there, which Vim drops from the text.
    pub(crate) fn decode_output(&mut self, data: &mut Vec<u8>, marked: bool) {
        // The bytes of a text that is no UTF-8 have to come back as they were.
        if self.buffer.form.encoding != Encoding::Plain || self.buffer.is_empty() {
            // A command gets UTF-8, whatever the file has, and what it leaves alone has to
            // come back too. So UTF-8 stays, also where fileencodings starts with another.
            let mark = Encoding::Utf8.mark();
            if self.forced.encoding.is_some() || std::str::from_utf8(data).is_err() {
                let _ = self.decode_characters(data, &mut Form::default());
            } else if data.starts_with(&mark) && !marked && !self.binary() {
                data.drain(..mark.len());
            }
        }
        let returns = data.iter().filter(|&&b| b == b'\r').count();
        let format = match Format::of(data, &[Format::Unix, Format::Dos]) {
            Some(Format::Dos) if self.buffer.form.ends != Format::Mac => Format::Dos,
            // Each carriage return is in front of a newline.
            Some(Format::Dos) if data.iter().filter(|&&b| b == b'\n').count() == returns => {
                Format::Dos
            }
            _ if self.buffer.form.ends == Format::Mac && returns > 0 => {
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
            editor.buffer.form.ends = format;
            let mut data = output.to_vec();
            editor.decode_output(&mut data, false);
            assert_eq!(data, text, "{output:?}");
        }
    }
}
