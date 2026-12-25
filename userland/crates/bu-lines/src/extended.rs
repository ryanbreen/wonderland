//! POSIX.1-2024 ex, command descriptions and argument list processing.
use super::{buffers::Leaving, seen, Editor, RegisterShape, Result, ADDRESS, WRITE};
use std::{
    ffi::OsStr,
    io::{self, Write},
    os::unix::ffi::OsStrExt,
};

fn fields(s: &[u8]) -> impl Iterator<Item = &[u8]> {
    s.split(u8::is_ascii_whitespace).filter(|s| !s.is_empty())
}
impl Editor {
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
        self.buffer.span_lines(lo, hi);
        Ok(())
    }
    pub fn arguments(&mut self, args: Vec<Vec<u8>>, recovering: bool) {
        self.arguments = args;
        self.recovering = recovering;
        self.index = 0;
        self.list_arguments();
    }
    pub(crate) fn show_args(&self, out: &mut dyn Write) -> Result<()> {
        let names: Vec<_> = (self.arguments.iter().enumerate())
            .map(|(i, name)| match i == self.index {
                true => [b"[", name.as_slice(), b"]"].concat(),
                false => name.clone(),
            })
            .map(|name| seen(&name).into_owned())
            .collect();
        // Measured: they go down the columns, one after the other.
        let cells = |name: &Vec<u8>| String::from_utf8_lossy(name).chars().count();
        let width = names.iter().map(cells).max().unwrap_or(0) + 1;
        let columns = self
            .cols
            .or_else(|| Some(self.terminal.as_ref()?.window().1));
        let count = ((columns.unwrap_or(80) + 1) / width).max(1);
        let rows = names.len().div_ceil(count).max(1);
        for row in 0..rows {
            let mut line = Vec::new();
            for (i, name) in names.iter().skip(row).step_by(rows).enumerate() {
                let gap = (i * width).saturating_sub(cells(&line));
                line.resize(line.len() + gap, b' ');
                line.extend_from_slice(name);
            }
            line.push(b'\n');
            out.write_all(&line).map_err(|_| WRITE)?;
        }
        Ok(())
    }
    /// Go to a file of the argument list.
    pub(crate) fn go_to_file(
        &mut self,
        index: usize,
        file: &[u8],
        force: bool,
        out: &mut dyn Write,
    ) -> Result<()> {
        if self.recovering {
            return self.recover(file, force);
        }
        let how = Leaving {
            force,
            write: true,
            ..Default::default()
        };
        // What is said about the file has its new number in the list.
        let before = std::mem::replace(&mut self.index, index);
        self.visit(file, how, out)
            .inspect_err(|_| self.index = before)
    }
    pub(crate) fn advance(
        &mut self,
        rewind: bool,
        force: bool,
        count: usize,
        args: &[u8],
        out: &mut dyn Write,
    ) -> Result<()> {
        let replacement = self.filenames(args)?;
        let index = if rewind || !replacement.is_empty() {
            0
        } else {
            self.index + count
        };
        let list = if replacement.is_empty() {
            &self.arguments
        } else {
            &replacement
        };
        let file = match list.get(index) {
            Some(file) => file.clone(),
            None if list.len() < 2 => return Err("Only one file"),
            None => return Err("Cannot go beyond last file"),
        };
        self.go_to_file(index, &file, force, out)?;
        if !replacement.is_empty() {
            self.arguments = replacement;
            self.all_seen = false;
            self.list_arguments();
        }
        self.go_on_from(index);
        Ok(())
    }
    /// Remember which file of the argument list this is, and whether there were all of them.
    pub fn go_on_from(&mut self, index: usize) {
        self.index = index;
        self.all_seen |= index + 1 >= self.arguments.len();
    }
    /// Fail once if there are files of the argument list that nobody has seen.
    pub(crate) fn check_arguments(&mut self) -> Result<()> {
        let more = self.arguments.len().saturating_sub(self.index + 1);
        if !self.options.ex || self.all_seen || more == 0 || self.asked_more > 0 {
            return Ok(());
        }
        // Only the next command can end the editor all the same.
        self.asked_more = 2;
        let s = if more == 1 { "" } else { "s" };
        Err(self.blame(
            format!("{more} more file{s} to edit").as_bytes(),
            "More files",
        ))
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
                    let how = Leaving {
                        force,
                        write: true,
                        ..Default::default()
                    };
                    self.visit(path, how, &mut io::sink())?;
                    self.went = None;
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
        Err(self.blame(tag, "Tag not found"))
    }
    pub fn current_name(&self) -> &[u8] {
        &self.name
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
        // Only blanks at the end of the line right before stand for the space.
        let mut spaced = data.last().is_some_and(blank);
        for row in from + 1..=to {
            let mut part = self.buffer.line(row).unwrap_or_default();
            at = data.len();
            if !plain {
                let blanks = part.iter().take_while(|b| blank(b)).count();
                part = &part[blanks..];
                let apart = !part.is_empty() && !part.starts_with(b")");
                if apart && !data.is_empty() && !spaced {
                    data.push(b' ');
                    if ends && self.flag("joinspaces") {
                        data.push(b' ');
                    }
                }
                // After an empty line there is one space.
                ends = matches!(part.last(), Some(b'.' | b'!' | b'?'));
                spaced = part.last().is_some_and(blank);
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
    pub fn open_mode(&self) -> bool {
        self.open_mode
    }
}
