//! POSIX.1-2024 ex, command descriptions and argument list processing.
use super::settings::{INVALID, UNKNOWN_OPTION};
use super::{seen, Editor, RegisterShape, Result, ADDRESS, MODIFIED, NO_MATCH, UNKNOWN, WRITE};
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    io::{self, Write},
    os::unix::ffi::OsStrExt,
};

type Table = BTreeMap<Vec<u8>, Vec<u8>>;
#[derive(Default)]
pub(crate) struct Maps {
    normal: Table,
    insert: Table,
    abbreviations: Table,
}
fn fields(s: &[u8]) -> impl Iterator<Item = &[u8]> {
    s.split(u8::is_ascii_whitespace).filter(|s| !s.is_empty())
}
impl Editor {
    pub fn mapping(&self, insert: bool, prefix: &[u8]) -> (bool, Option<Vec<u8>>) {
        let table = if insert {
            &self.maps.insert
        } else {
            &self.maps.normal
        };
        (
            table.keys().any(|key| key.starts_with(prefix)),
            table.get(prefix).cloned(),
        )
    }
    pub fn abbreviation(&self, word: &[u8]) -> Option<Vec<u8>> {
        self.maps.abbreviations.get(word).cloned()
    }
    pub(crate) fn map_command(
        &mut self,
        ab: bool,
        insert: bool,
        remove: bool,
        s: &[u8],
        out: &mut dyn Write,
    ) -> Result<()> {
        let table = if ab {
            &mut self.maps.abbreviations
        } else if insert {
            &mut self.maps.insert
        } else {
            &mut self.maps.normal
        };
        let end = s
            .iter()
            .position(u8::is_ascii_whitespace)
            .unwrap_or(s.len());
        let (key, rest) = s.split_at(end);
        let value = rest.trim_ascii_start();
        if remove {
            table.remove(key).ok_or("Mapping not found")?;
        } else if value.is_empty() {
            for (k, v) in table.iter().filter(|(k, _)| k.starts_with(key)) {
                out.write_all(&[k.as_slice(), b"\t", v, b"\n"].concat())
                    .map_err(|_| WRITE)?;
            }
        } else {
            table.insert(key.to_vec(), value.to_vec());
        }
        Ok(())
    }
    pub fn macro_bytes(&mut self, key: u8) -> Result<Vec<u8>> {
        let reg = if key == b'@' {
            self.last_macro.ok_or("No previous macro")?
        } else {
            key
        };
        if reg == b':' {
            if self.last_command.is_empty() {
                return Err("No previous command");
            }
            self.last_macro = Some(reg);
            return Ok([b":", self.last_command.as_slice(), b"\r"].concat());
        }
        let (lines, shape) = self.buffer.register(reg).ok_or("Empty register")?;
        self.last_macro = Some(reg);
        let mut data = lines.join(&b'\n');
        if shape != RegisterShape::Chars {
            data.push(b'\n');
        }
        Ok(data)
    }
    pub fn indentation(&self, bytes: &[u8], right: bool) -> Vec<u8> {
        let ts = self.num("tabstop").max(1);
        let sw = self.shift_width();
        let mut width = 0;
        for &b in bytes {
            match b {
                b' ' => width += 1,
                b'\t' => width += ts - width % ts,
                _ => break,
            }
        }
        let round = self.flag("shiftround");
        let n = match right {
            true if round => (width / sw + 1) * sw,
            true => width + sw,
            false if round => width.saturating_sub(1) / sw * sw,
            false => width.saturating_sub(sw),
        };
        self.gap(0, n)
    }
    pub fn shift(&mut self, lo: usize, hi: usize, right: bool) -> Result<()> {
        self.buffer.check(lo, hi)?;
        for row in lo..=hi {
            let line = self.buffer.line(row).ok_or(ADDRESS)?;
            if !line.is_empty() {
                let mut text = self.indentation(line, right);
                let blanks = line
                    .iter()
                    .take_while(|b| matches!(b, b' ' | b'\t'))
                    .count();
                text.extend_from_slice(&line[blanks..]);
                self.buffer.edit(row - 1, 1, vec![text.into()])?;
            } else {
                self.buffer.touch(row);
            }
        }
        Ok(())
    }
    pub fn arguments(&mut self, args: Vec<Vec<u8>>, recovering: bool) {
        self.arguments = args;
        self.recovering = recovering;
        self.index = 0;
    }
    pub(crate) fn show_args(&self, out: &mut dyn Write) -> Result<()> {
        for (i, name) in self.arguments.iter().enumerate() {
            if i > 0 {
                out.write_all(b" ").map_err(|_| WRITE)?;
            }
            let data = if i == self.index {
                [b"[", name.as_slice(), b"]"].concat()
            } else {
                name.clone()
            };
            out.write_all(&seen(&data)).map_err(|_| WRITE)?;
        }
        writeln!(out).map_err(|_| WRITE)
    }
    fn leave(&mut self, force: bool) -> Result<()> {
        if !force && self.buffer.modified() {
            if !self.flag("autowrite") {
                return Err(MODIFIED);
            }
            self.file_command(b'w', None, b"", false, &mut io::sink())?;
        }
        Ok(())
    }
    pub(crate) fn advance(
        &mut self,
        rewind: bool,
        force: bool,
        args: &[u8],
        out: &mut dyn Write,
    ) -> Result<()> {
        let replacement = fields(args)
            .map(|f| self.filename(f))
            .collect::<Result<Vec<_>>>()?;
        let index = if rewind || !replacement.is_empty() {
            0
        } else {
            self.index + 1
        };
        let list = if replacement.is_empty() {
            &self.arguments
        } else {
            &replacement
        };
        let file = list.get(index).ok_or("No more files")?.clone();
        self.leave(force)?;
        if self.recovering {
            self.recover(&file, true)?;
        } else {
            self.open(&file, out)?;
        }
        if !replacement.is_empty() {
            self.arguments = replacement;
        }
        self.index = index;
        self.buffer.focus(1);
        Ok(())
    }
    pub fn tag(&mut self, tag: &[u8], force: bool) -> Result<()> {
        // POSIX ctags output. Parse the third field as an address.
        let limit = self.num("taglength");
        for file in fields(self.value("tags").to_vec().as_slice()) {
            let Ok(data) = std::fs::read(OsStr::from_bytes(file)) else {
                continue;
            };
            for line in data.split(|b| *b == b'\n') {
                let mut parts = line.splitn(3, |b| *b == b'\t');
                let (Some(key), Some(path), Some(addr)) =
                    (parts.next(), parts.next(), parts.next())
                else {
                    continue;
                };
                if key != tag
                    && (limit == 0
                        || key.len() < limit
                        || tag.len() < limit
                        || key[..limit] != tag[..limit])
                {
                    continue;
                }
                if self.name != path {
                    self.leave(force)?;
                    self.open(path, &mut io::sink())?;
                }
                let mut rest = addr;
                let row = self.address(&mut rest)?.ok_or(ADDRESS)?;
                if !rest.is_empty() && !rest.starts_with(b";\"") {
                    return Err(ADDRESS);
                }
                self.buffer.focus(row);
                return Ok(());
            }
        }
        Err("Tag not found")
    }
    pub fn current_name(&self) -> &[u8] {
        &self.name
    }
    pub fn alternate_name(&self) -> &[u8] {
        &self.alternate
    }
    pub fn last_pattern(&self) -> &[u8] {
        &self.last_pattern
    }
    /// The text of some lines as one line, and where the last of them starts in it. A space
    /// goes between two, and with joinspaces two spaces after the end of a sentence, unless
    /// `plain` is set.
    pub fn joined(&self, from: usize, to: usize, plain: bool) -> (Vec<u8>, usize) {
        let blank = |b: &u8| matches!(b, b' ' | b'\t');
        let mut data = self.buffer.line(from).unwrap_or_default().to_vec();
        let mut at = data.len();
        let mut ends = matches!(data.last(), Some(b'.' | b'!' | b'?'));
        for row in from + 1..=to {
            let mut part = self.buffer.line(row).unwrap_or_default();
            at = data.len();
            if !plain {
                let blanks = part.iter().take_while(|b| blank(b)).count();
                part = &part[blanks..];
                let apart = !part.is_empty() && !part.starts_with(b")");
                if data.last().is_some_and(|b| apart && !blank(b)) {
                    data.push(b' ');
                    if ends && self.flag("joinspaces") {
                        data.push(b' ');
                    }
                }
                // After an empty line there is one space.
                ends = matches!(part.last(), Some(b'.' | b'!' | b'?'));
            }
            data.extend_from_slice(part);
        }
        (data, at)
    }
    /// The last command line of a screen editor.
    pub fn last_command(&self) -> &[u8] {
        &self.last_command
    }
    pub fn remember_command(&mut self, line: &[u8]) {
        self.last_command = line.to_vec();
    }
    /// An error with the option or the command that it is about.
    pub fn explain(&mut self, error: &str) -> Vec<u8> {
        let mut detail = std::mem::take(&mut self.detail);
        let sought = matches!(error, NO_MATCH | "Pattern not found");
        if sought {
            detail.clone_from(&self.last_pattern);
        }
        let mut text = error.as_bytes().to_vec();
        if !detail.is_empty() && (sought || matches!(error, UNKNOWN | INVALID | UNKNOWN_OPTION)) {
            text.extend_from_slice(b": ");
            text.extend(detail);
        }
        text
    }
    pub fn open_mode(&self) -> bool {
        self.open_mode
    }
}
