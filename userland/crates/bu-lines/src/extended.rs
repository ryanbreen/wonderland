//! POSIX.1-2024 ex, command descriptions and argument list processing.
use super::{buffers::Leaving, seen, Editor, RegisterShape, Result, ADDRESS, NO_COPY, WRITE};
use bu_bytes::{ByteSlice, Unit};
use std::io::Write;

impl Editor {
    pub fn macro_bytes(&mut self, key: u8) -> Result<Vec<u8>> {
        let reg = if key == b'@' {
            self.last_macro.ok_or("No previous macro")?
        } else {
            key
        };
        if reg == b':' {
            if self.last_command.is_empty() {
                return Err("No previous command line");
            }
            self.last_macro = Some(reg);
            return Ok([b":", self.last_command.as_slice(), b"\r"].concat());
        }
        if !reg.is_ascii_alphanumeric() && !b"\".*+-/=_".contains(&reg) {
            return Err(self.blame(&[reg], "Invalid register"));
        }
        // Measured: an empty one is the last one all the same.
        self.last_macro = Some(reg);
        let (lines, shape) = self.buffer.register(reg).ok_or("Empty register")?;
        let mut data = lines.join(&b'\n');
        if shape != RegisterShape::Chars {
            data.push(b'\n');
        }
        Ok(data)
    }
    pub fn indentation(&self, bytes: &[u8], right: bool) -> Vec<u8> {
        let (tabs, steps) = (self.stops(), self.shift_stops());
        let mut width = 0;
        for &b in bytes {
            match b {
                b' ' => width += 1,
                b'\t' => width = tabs.after(width),
                _ => break,
            }
        }
        let round = self.flag("shiftround");
        let last = width.saturating_sub(1);
        let n = match right {
            true if round => steps.after(width),
            true => width + steps.apart(width),
            false if round => steps.back(last),
            false => width.saturating_sub(steps.apart(last)),
        };
        self.indent(bytes, n)
    }
    /// The blanks of so many columns for a line. With preserveindent they stay what they are
    /// in the line, as far as they go.
    pub fn indent(&self, line: &[u8], width: usize) -> Vec<u8> {
        match self.flag("preserveindent") {
            true => self.copied_indent(line, width),
            false => self.gap(0, width),
        }
    }
    /// As many of the blanks that a line starts with as there is room for, and others after.
    pub fn copied_indent(&self, line: &[u8], width: usize) -> Vec<u8> {
        let columns = super::Columns {
            tabstop: self.stops(),
            list: false,
        };
        let blanks = line
            .iter()
            .take_while(|b| matches!(b, b' ' | b'\t'))
            .count();
        let fits = columns
            .cells_of(&line[..blanks])
            .take_while(|(_, start, cells)| start + cells <= width);
        let kept = &line[..fits.count()];
        let from = columns.width(kept);
        [kept, &self.gap(from, width - from)].concat()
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
        let vacant = self.name.is_empty() && self.others.is_empty() && self.buffer.is_empty();
        if let Some(first) = self.arguments.first().filter(|_| vacant) {
            // It is opened next, and has the first number.
            self.name.clone_from(first);
        }
        self.list_arguments();
    }
    pub fn first_argument(&self) -> Option<Vec<u8>> {
        self.arguments.first().cloned()
    }
    pub(crate) fn show_args(&self, out: &mut dyn Write) -> Result<()> {
        let names: Vec<_> = (self.arguments.iter().enumerate())
            .map(|(i, name)| match i == self.index {
                true => [b"[", name.as_slice(), b"]"].concat(),
                false => name.clone(),
            })
            .map(|name| seen(&name).into_owned())
            .collect();
        if names.is_empty() {
            return Ok(());
        }
        // Measured: they go down the columns, one after the other.
        let cells = |name: &Vec<u8>| String::from_utf8_lossy(name).chars().count();
        let width = names.iter().map(cells).max().unwrap_or(0) + 1;
        let count = ((self.screen_columns() + 1) / width).max(1);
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
            // Only some of the files need to have a copy.
            match self.recover(file, force) {
                Err(NO_COPY) => {}
                result => return result,
            }
        }
        let how = Leaving {
            force,
            write: true,
            ..Default::default()
        };
        // What is said about the file has its new number in the list.
        let before = std::mem::replace(&mut self.index, index);
        self.by_number = true;
        let result = self.visit(file, how, out);
        self.by_number = false;
        result.inspect_err(|_| self.index = before)?;
        // Measured: unlike :edit, the commands of the list leave a jump where they arrive.
        self.leave_jump(self.buffer.dot, self.cursor);
        Ok(())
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
        let left = format!("{more} more file{s} to edit");
        let question = format!("{left}.  Quit anyway?");
        match self.asks_whether(question.as_bytes(), true)? {
            true => Ok(()),
            false => Err(self.blame(left.as_bytes(), "More files")),
        }
    }
    pub fn current_name(&self) -> &[u8] {
        &self.name
    }
    pub fn last_pattern(&self) -> &[u8] {
        &self.last_pattern
    }
    /// Whether a blank goes between two texts that are joined. With M or B in formatoptions none
    /// goes next to a character after the first 256.
    pub fn parts(&self, one: &[u8], two: &[u8]) -> bool {
        let far = |unit: Option<Unit>| matches!(unit, Some(Unit::Scalar(c)) if c as u32 > 255);
        let (one, two) = (far(one.units().next_back()), far(two.units().next()));
        !(self.formats(b'M') && (one || two) || self.formats(b'B') && one && two)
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
        let comments = self.formats(b'j').then(|| self.comments());
        for row in from + 1..=to {
            let mut part = self.buffer.line(row).unwrap_or_default();
            if let Some(comments) = &comments {
                // The marks of a comment that goes on are not wanted inside a line.
                let before = self.buffer.line(row - 1).unwrap_or_default();
                part = &part[comments.dropped(before, part)..];
            }
            at = data.len();
            if !plain {
                let blanks = part.iter().take_while(|b| blank(b)).count();
                part = &part[blanks..];
                let apart = !part.is_empty() && !part.starts_with(b")") && self.parts(&data, part);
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
        // @: runs it again, and one that a script of the sandbox typed would run outside.
        if self.sandboxes == 0 {
            self.last_command = line.to_vec();
        }
    }
    pub fn open_mode(&self) -> bool {
        self.open_mode
    }
}
