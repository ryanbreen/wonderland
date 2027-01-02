#![forbid(unsafe_code)]
mod options;
mod output;
mod search;

use bu_bytes::Charset;
use bu_diag::{Diagnostics, TROUBLE};
use bu_walk::{
    tree::{At, Event, Next},
    Follow,
};
pub use options::TABLE as OPTIONS;
use bu_messages::{raw, text, tr, Message};
use options::{Binary, Dirs, Name, Options};
use output::{Output, Palette, Row};
use search::Search;
use std::{
    collections::VecDeque,
    ffi::OsStr,
    fs::{self, File, Metadata},
    io::{self, Read, Seek, SeekFrom, Write},
    ops::Range,
    os::{fd::AsFd, unix::ffi::OsStrExt},
    path::Path,
    process::ExitCode,
};

fn identity(m: &Metadata) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    m.is_file().then_some((m.dev(), m.ino()))
}

/// Whether standard output is the null device.
fn unseen() -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt;
    let out = File::from(io::stdout().as_fd().try_clone_to_owned()?).metadata()?;
    let null = fs::metadata("/dev/null")?;
    Ok((out.dev(), out.ino()) == (null.dev(), null.ino()))
}

fn report(message: Message) {
    bu_io::send_held();
    text!("grep: %s\n", message).tell();
}
fn report_error(path: &OsStr, error: &io::Error) {
    report(text!("%s: %s", shown(path), error));
}
/// The name of a file in a message.
fn shown(name: &OsStr) -> Message {
    // The original writes the name as it is, as before each line that it finds.
    raw(name.as_bytes())
}

struct Run<'a, W> {
    opts: &'a Options,
    search: Search,
    output: Option<(u64, u64)>,
    palette: Palette,
    out: &'a mut W,
    matched: bool,
    failed: bool,
    printed: bool,
    /// Room for a block, which each file takes from the one before it.
    room: Vec<u8>,
}

/// The size of a block. A NUL makes a file binary from the block that holds
/// it, so this decides which lines come before the message about that.
const BLOCK: usize = 96 * 1024;

/// A file whose reads end at multiples of BLOCK, also after the shorter ones
/// of a pipe.
struct Blocks {
    file: File,
    /// What is left before the next multiple.
    room: usize,
    buffer: Vec<u8>,
    /// What is there of the buffer and not taken yet.
    ready: Range<usize>,
    /// The bytes of a file whose size is known that are not read yet.
    left: Option<u64>,
}

impl Blocks {
    fn new(file: File, mut buffer: Vec<u8>, size: Option<u64>) -> Self {
        buffer.resize(BLOCK, 0);
        Self {
            file,
            room: BLOCK,
            buffer,
            ready: 0..0,
            left: size,
        }
    }

    /// The bytes that are ready. There are none at the end of the file.
    fn fill(&mut self) -> io::Result<&[u8]> {
        if self.ready.is_empty() && self.left != Some(0) {
            let n = loop {
                match self.file.read(&mut self.buffer[..self.room]) {
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    result => break result?,
                }
            };
            self.room = if n == self.room { BLOCK } else { self.room - n };
            self.ready = 0..n;
            // A file that has become longer is read to its end.
            self.left = self.left.and_then(|left| left.checked_sub(n as u64));
        }
        Ok(&self.buffer[self.ready.clone()])
    }

    fn consume(&mut self, count: usize) {
        self.ready.start += count;
    }
}

/// Whether BLOCK has a NUL, and whether it has a byte outside ASCII.
fn survey(block: &[u8]) -> (bool, bool) {
    // So many bytes side by side, so that none waits for the one before it.
    let (parts, rest) = block.as_chunks::<128>();
    let (mut low, mut high) = ([u8::MAX; 128], [0; 128]);
    for part in parts {
        for ((low, high), &b) in low.iter_mut().zip(&mut high).zip(part) {
            *low = b.min(*low);
            *high |= b;
        }
    }
    let low = low.iter().chain(rest).fold(u8::MAX, |low, &b| b.min(low));
    let high = high.iter().chain(rest).fold(0, |high, &b| high | b);
    (low == 0, high >= 0x80)
}

#[test]
fn a_survey_finds_one_byte_anywhere() {
    for len in [0, 1, 127, 128, 129, 300] {
        let mut text = vec![b'a'; len];
        assert_eq!(survey(&text), (false, false));
        for at in 0..len {
            for (byte, found) in [(0, (true, false)), (0x80, (false, true))] {
                text[at] = byte;
                assert_eq!(survey(&text), found, "{len} {at}");
            }
            text[at] = b'a';
        }
    }
}

/// Whether TEXT is UTF-8. Most of it is likely to be ASCII.
fn valid(mut text: &[u8]) -> bool {
    const PART: usize = 64;
    while !text.is_empty() {
        let high = |part: &[u8]| part.iter().fold(0, |any, &b| any | b) >= 0x80;
        let plain = text.chunks_exact(PART).position(high);
        text = &text[plain.map_or(text.len() - text.len() % PART, |n| n * PART)..];
        let part = &text[..text.len().min(PART)];
        let n = match std::str::from_utf8(part) {
            Ok(_) => part.len(),
            // The part can end inside a character. The next one starts with it.
            Err(e) if e.error_len().is_none() && part.len() < text.len() => e.valid_up_to(),
            Err(_) => return false,
        };
        text = &text[n..];
    }
    true
}

#[test]
fn a_block_is_valid_as_a_string_is() {
    for at in 0..200 {
        for piece in [
            "é".as_bytes(),
            "€€".as_bytes(),
            "😀".as_bytes(),
            b"\xff",
            b"\xe2\x82",
            b"\xc3",
        ] {
            let mut text = vec![b'a'; at];
            text.extend_from_slice(piece);
            for tail in 0..70 {
                assert_eq!(
                    valid(&text),
                    std::str::from_utf8(&text).is_ok(),
                    "{at} {tail}"
                );
                text.push(b'b');
            }
        }
    }
}

/// Print each match in BLOCK, which ends at LF, on a line of its own. NUMBER is
/// the number of lines before. With CHECK, text that is not UTF-8 is left out.
/// The result is the number of lines with a match.
fn scan_matches(
    re: search::Lines,
    block: &[u8],
    check: bool,
    number: &mut usize,
    printer: &mut Output<impl Write>,
) -> io::Result<usize> {
    let mut count = 0;
    let mut pos = 0;
    let mut counted = 0;
    while let Some(range) = re.candidate(block, pos)? {
        pos = range.end + 1;
        let line = &block[range.clone()];
        let mut from = 0;
        let mut hit = false;
        let mut pending = Default::default();
        while let Some(span) = re.find(line, from, &mut pending)? {
            if !hit && printer.opts.number {
                *number += newlines(&block[counted..range.start]) + 1;
                counted = pos;
            }
            hit = true;
            // An empty match selects its line, but has nothing to print.
            if span.is_empty() {
                match search::advance(printer.opts.charset, line, span.end) {
                    Some(next) => from = next,
                    None => break,
                }
                continue;
            }
            from = span.end;
            if check && !valid(&line[span.clone()]) {
                printer.suppressed = true;
                break;
            }
            printer.line(*number, &line[span], ':')?;
            printer.out.write_all(b"\n")?;
        }
        count += usize::from(hit);
    }
    if printer.opts.number {
        *number += newlines(&block[counted..]);
    }
    Ok(count)
}

/// The lines of TEXT, each with its end.
fn whole_lines(mut text: &[u8]) -> impl Iterator<Item = &[u8]> {
    std::iter::from_fn(move || {
        let end = bu_regex::find_byte(text, b'\n').map_or(text.len(), |i| i + 1);
        let (line, rest) = text.split_at(end);
        text = rest;
        (!line.is_empty()).then_some(line)
    })
}

fn newlines(text: &[u8]) -> usize {
    bu_regex::count_byte(text, b'\n')
}

/// Where the last COUNT lines of TEXT start, which is empty or ends at LF.
fn step_back(text: &[u8], count: usize) -> usize {
    let mut start = text.len();
    for _ in 0..count {
        if start == 0 {
            break;
        }
        let line = &text[..start - 1];
        start = line.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
    }
    start
}

/// Write whole LINES. With CHECK, leave out those that are not UTF-8.
fn write_lines(lines: &[u8], check: bool, printer: &mut Output<impl Write>) -> io::Result<()> {
    if !check || valid(lines) {
        return printer.out.write_all(lines);
    }
    for line in whole_lines(lines) {
        if valid(line) {
            printer.out.write_all(line)?;
        } else {
            printer.suppressed = true;
        }
    }
    Ok(())
}

/// Scan BLOCK, which ends at LF. A match selects its line, and inverted output
/// can copy the whole gap between two. NUMBER is the number of lines before.
/// With CHECK, lines that are not UTF-8 are left out.
fn scan_lines(
    re: search::Lines,
    block: &[u8],
    check: bool,
    number: &mut usize,
    printer: &mut Output<impl Write>,
) -> io::Result<usize> {
    let o = printer.opts;
    if o.count && !printer.first {
        let count = re.count(block)?;
        return Ok(if o.invert {
            newlines(block) - count
        } else {
            count
        });
    }
    let plain = !o.number && !printer.show;
    let mut count = 0;
    let mut pos = 0;
    // Lines side by side are written together.
    let mut ready = 0..0;
    while pos < block.len() {
        let hit = match re.line(block, pos) {
            Ok(hit) => hit,
            Err(e) => {
                write_lines(&block[ready], check, printer)?;
                return Err(e);
            }
        };
        let (start, end) = hit.map_or((block.len(), block.len()), |r| (r.start, r.end + 1));
        let selected = if o.invert { pos..start } else { start..end };
        if o.number && !o.invert {
            *number += newlines(&block[pos..start]);
        }
        if !selected.is_empty() {
            if printer.first {
                return Ok(1);
            }
            if plain {
                if selected.start != ready.end {
                    write_lines(&block[std::mem::take(&mut ready)], check, printer)?;
                    ready.start = selected.start;
                }
                ready.end = selected.end;
                count += 1;
            } else {
                for line in whole_lines(&block[selected]) {
                    *number += 1;
                    if check && !valid(line) {
                        printer.suppressed = true;
                        continue;
                    }
                    printer.line(*number, line, ':')?;
                }
                count += 1;
            }
        }
        if o.number && o.invert && start < end {
            *number += 1;
        }
        pos = end;
    }
    write_lines(&block[ready], check, printer)?;
    Ok(count)
}

/// The lines near those selected in a block, which are printed with them.
struct Nearby<'a, 'b, W> {
    block: &'a [u8],
    printer: &'a mut Output<'b, W>,
    /// Leave out lines that are not UTF-8.
    check: bool,
    /// The number of lines before the block.
    before: usize,
    /// How far the lines are printed or counted, and the number of lines before that.
    counted: (usize, usize),
    /// Where the last line that was printed ends.
    end: Option<usize>,
}

impl<W: Write> Nearby<'_, '_, W> {
    /// Print whole LINES.
    fn print(&mut self, lines: Range<usize>, mark: char) -> io::Result<()> {
        if lines.is_empty() {
            return Ok(());
        }
        let text = &self.block[lines.clone()];
        let clean = !self.check || valid(text);
        if clean && !self.printer.opts.number && !self.printer.show {
            self.gap(lines.start)?;
            self.end = Some(lines.end);
            return self.printer.out.write_all(text);
        }
        let mut start = lines.start;
        if self.printer.opts.number {
            let (at, number) = self.counted;
            self.counted = (start, number + newlines(&self.block[at..start]));
        }
        for line in whole_lines(text) {
            self.gap(start)?;
            if clean || valid(line) {
                self.printer.line(self.counted.1 + 1, line, mark)?;
            } else {
                self.printer.suppressed = true;
            }
            start += line.len();
            self.counted = (start, self.counted.1 + 1);
            self.end = Some(start);
        }
        Ok(())
    }
    /// The next line that is printed starts at START.
    fn gap(&mut self, start: usize) -> io::Result<()> {
        let previous = self.printer.previous;
        let apart = match self.end {
            Some(end) => end != start,
            None => previous == 0 || previous < self.before || start > 0,
        };
        if std::mem::replace(self.printer.printed, true) && apart {
            self.printer.separate()?;
        }
        Ok(())
    }
}

/// Scan BLOCK, which ends at LF, and print the lines near those that are selected too.
/// HISTORY has lines before it that may still be printed, and TRAILING is how many of its
/// own lines are due.
fn scan_nearby(
    re: search::Lines,
    block: &[u8],
    check: bool,
    number: &mut usize,
    printer: &mut Output<impl Write>,
    history: &mut VecDeque<Row>,
    trailing: &mut usize,
) -> io::Result<usize> {
    let o = printer.opts;
    let mut out = Nearby {
        block,
        printer,
        check,
        before: *number,
        counted: (0, *number),
        end: None,
    };
    let (mut count, mut pos, mut done) = (0, 0, 0);
    // The first COUNT lines of the block from START on, up to END.
    let forward = |start: usize, end: usize, count: &mut usize| {
        let mut at = start;
        while at < end && *count > 0 {
            at += bu_regex::find_byte(&block[at..end], b'\n').map_or(end - at, |i| i + 1);
            *count -= 1;
        }
        at
    };
    while pos < block.len() {
        let hit = re.line(block, pos)?;
        let (start, end) = hit.map_or((block.len(), block.len()), |r| (r.start, r.end + 1));
        let selected = if o.invert { pos..start } else { start..end };
        pos = end;
        if selected.is_empty() {
            continue;
        }
        let after = forward(done, selected.start, trailing);
        out.print(done..after, '-')?;
        let near = after + step_back(&block[after..selected.start], o.before);
        // All that is left of the lines before this one may not be enough.
        let short = near == 0 && !history.is_empty();
        if short {
            let here = newlines(&block[..selected.start]);
            let spare = (history.len() + here).saturating_sub(o.before);
            for row in history.drain(..).skip(spare) {
                out.printer.row(&row, false)?;
            }
        }
        history.clear();
        out.print(near..selected.start, '-')?;
        out.print(selected.clone(), ':')?;
        done = selected.end;
        *trailing = o.after;
        count += 1;
    }
    let after = forward(done, block.len(), trailing);
    out.print(done..after, '-')?;
    let end = out.end;
    *number += newlines(block);
    if let Some(end) = end {
        printer.previous = *number - newlines(&block[end..]);
    }
    let rest = &block[after..];
    let rest = &rest[step_back(rest, o.before)..];
    let mut line = *number - newlines(rest);
    for text in rest.split_inclusive(|&b| b == b'\n') {
        line += 1;
        if history.len() == o.before {
            history.pop_front();
        }
        history.push_back(Row {
            bytes: text[..text.len() - 1].to_vec(),
            line,
            offset: 0,
            hits: Vec::new(),
        });
    }
    Ok(count)
}

/// Copy a block of a binary file. A NUL ends a line there, so it becomes an LF.
fn ends_for_nulls(block: &[u8], copy: &mut Vec<u8>) {
    copy.clear();
    copy.extend_from_slice(block);
    for byte in copy {
        *byte = if *byte == 0 { b'\n' } else { *byte };
    }
}

impl<W: Write> Run<'_, W> {
    fn error(&mut self, path: &OsStr, e: io::Error) {
        self.failed = true;
        if !self.opts.silent {
            report_error(path, &e);
        }
    }

    fn operand(&mut self, file: &OsStr) -> io::Result<()> {
        let o = self.opts;
        let path = Path::new(file);
        let show = o.filename.unwrap_or(o.files.len() > 1);
        if file == "-" {
            return self.scan(bu_sys::stdin_file(), Name(o.label.as_deref()), show, true);
        }
        let meta = match fs::metadata(path) {
            Ok(m) => m,
            Err(e) => {
                self.error(file, e);
                return Ok(());
            }
        };
        if !meta.is_dir() {
            if meta.is_file() || o.devices.unwrap_or(true) {
                let opened = File::open(file);
                // The name counts only after that, so an error is told for every operand.
                if opened.is_err() || o.accepts(path, false, true) {
                    self.scan(opened, Name(Some(file)), show, false)?;
                }
            }
            return Ok(());
        }
        if !o.implicit && !o.accepts(path, true, true) {
            return Ok(());
        }
        match o.dirs {
            Dirs::Skip => return Ok(()),
            // The read fails. A name for -L or a count of 0 is written all the same.
            Dirs::Read => return self.scan(File::open(file), Name(Some(file)), show, false),
            Dirs::Recurse => {}
        }
        let start = path;
        let mut result = Ok(());
        let follow = if o.logical {
            Follow::Logical
        } else {
            Follow::Arguments
        };
        let options = bu_walk::Options {
            follow,
            direct: true,
            reads: true,
            ..Default::default()
        };
        bu_walk::tree::walk(start, options, false, |path, at, event| {
            let short = if o.implicit {
                path.strip_prefix(".").unwrap_or(path)
            } else {
                path
            };
            let name = short.as_os_str();
            match event {
                // What is in an excluded directory cannot fail.
                Event::Enter if path != start && !o.accepts(short, true, false) => {
                    return Next::Skip;
                }
                Event::Unread(e) => self.error(name, e),
                // The walk does not enter it, so it comes without Enter.
                Event::Cycle if path != start && !o.accepts(short, true, false) => {}
                Event::Cycle => {
                    if !o.silent {
                        report(tr!("%s: warning: recursive directory loop", shown(name)));
                    }
                }
                Event::Leaf(kind) => {
                    result = self.leaf(kind, at, path, name);
                }
                _ => {}
            }
            // Once -q succeeds, there is no other file to open.
            if result.is_err() || o.quiet && self.matched {
                return Next::Stop;
            }
            Next::On
        });
        result
    }

    /// Search a file of a tree. KIND is what the walk knows of it, or 0.
    fn leaf(&mut self, kind: u32, at: At, path: &Path, name: &OsStr) -> io::Result<()> {
        let o = self.opts;
        let devices = o.devices.unwrap_or(o.logical);
        let show = o.filename.unwrap_or(true);
        let file = match (kind, at.entry()) {
            (bu_sys::S_IFLNK, _) => return Ok(()),
            _ if !o.accepts(Path::new(name), false, false) => return Ok(()),
            // This does not wait for a pipe that took the place of the file.
            (bu_sys::S_IFREG, Some(entry)) => entry.open_read(o.logical, false),
            _ if kind == 0 || devices => File::open(path),
            _ => return Ok(()),
        };
        self.scan(file, Name(Some(name)), show, false)
    }

    /// Search a file. A failed match is an error of its own kind, which names the file.
    fn scan(
        &mut self,
        file: io::Result<File>,
        name: Name<'_>,
        show: bool,
        stdin: bool,
    ) -> io::Result<()> {
        self.scan_file(file, name, show, stdin)
            .map_err(|e| {
                if e.get_ref().is_none() {
                    return e;
                }
                let name = match name.0 {
                    // The same, but for what is no character.
                    Some(name) => raw(name.display().to_string()),
                    None => tr!("(standard input)"),
                };
                let failed = bu_diag::reason(&e);
                io::Error::other(match failed == "exceeded PCRE's backtracking limit" {
                    true => tr!("%s: exceeded PCRE's backtracking limit", name),
                    // The library of Perl's expressions speaks English.
                    false => text!("%s: %s", name, failed),
                })
            })
    }

    fn scan_file(
        &mut self,
        file: io::Result<File>,
        name: Name<'_>,
        show: bool,
        stdin: bool,
    ) -> io::Result<()> {
        let o = self.opts;
        // Standard input is a duplicate, so -m can put the shared open file
        // description back just after the last selected record, even with -A.
        let mut f = match file {
            Ok(f) => f,
            Err(e) => {
                self.error(name.text(), e);
                return Ok(());
            }
        };
        let meta = f.metadata().ok();
        let plain = meta.as_ref().is_some_and(Metadata::is_file);
        let whole = meta.as_ref().filter(|_| plain).map_or(0, Metadata::len);
        let size = if stdin { 0 } else { whole };
        if !o.quiet
            && !o.count
            && o.list.is_none()
            && self.output.is_some()
            && meta.as_ref().and_then(identity) == self.output
        {
            self.failed = true;
            if !o.silent {
                report(tr!("%s: input file is also the output", shown(name.text())));
            }
            return Ok(());
        }
        // One match says all there is to say of a file. A pipe is read to its end.
        let first = o.quiet || o.list.is_some() || o.unseen && plain && o.max.is_none();
        let start = if stdin && o.max.is_some() {
            f.stream_position().ok()
        } else {
            None
        };
        // -T aligns numbers on the size of a regular file. The size of a pipe
        // is unknown, so its numbers take the width of the largest offset.
        let width = if !o.tab {
            0
        } else if whole > 0 {
            whole.to_string().len()
        } else if meta.is_some() && !plain {
            i64::MAX.to_string().len()
        } else {
            0
        };
        // Some files of the kernel say that they are empty, and are not.
        let known = Some(size).filter(|size| *size > 0);
        let mut input = Blocks::new(f, std::mem::take(&mut self.room), known);
        let mut resume = None;
        let mut printer = Output {
            out: self.out,
            opts: o,
            palette: &self.palette,
            name,
            show,
            width,
            previous: 0,
            suppressed: false,
            first,
            printed: &mut self.printed,
            head: Vec::new(),
        };
        let mut history = VecDeque::new();
        let (mut number, mut offset, mut count, mut trailing) = (0, 0, 0, 0);
        let mut binary = false;
        let matched = self.matched;
        let ordinary = !o.quiet && o.list.is_none() && !o.count;
        let limit = o.max.unwrap_or(usize::MAX);
        let mut read_error = None;
        let mut inspected = 0usize;
        // The bytes at the end of the buffer that are not a whole line.
        let mut partial = 0;
        let detect = o.binary != Binary::Text && o.delim != 0;
        let lines = if o.delim == b'\n'
            && !o.byte
            && !o.tab
            && !(o.context && o.only)
            && !(o.only && o.invert)
            && !o.color
            && !o.flush
            && o.max.is_none()
        {
            self.search.lines()
        } else {
            None
        };
        // Other output takes the lines one at a time, but only those near a
        // match. NEAR is how many bytes of the buffer are left to take so.
        let skip = self
            .search
            .lines()
            .filter(|_| lines.is_none() && o.delim == b'\n' && !o.invert);
        let mut near = 0;
        // In a binary file, where the first match is all that counts, a copy of the block shows
        // which lines cannot have it.
        let ends_at_first = o.quiet || o.list.is_some() || !o.count;
        let skip_binary =
            (self.search.lines()).filter(|_| ends_at_first && o.delim == b'\n' && !o.invert);
        let mut copy = Vec::new();
        let mut fresh = false;
        let mut ascii = false;
        'records: while count < limit || trailing > 0 {
            let mut bytes = Vec::new();
            let mut len = 0;
            let mut repeats = 1;
            loop {
                let buf = match input.fill() {
                    Ok([]) if len == 0 => break 'records,
                    Ok([]) => break,
                    Ok(buf) => buf,
                    Err(e) => {
                        read_error = Some(e);
                        break 'records;
                    }
                };
                // Classify the buffered block before publishing its first line.
                if inspected == 0 {
                    inspected = buf.len();
                    fresh = true;
                    if lines.or(skip).or(skip_binary).is_some() {
                        let last = buf.iter().rposition(|&b| b == b'\n');
                        partial = buf.len() - last.map_or(0, |i| i + 1);
                    }
                    if detect && !binary {
                        let (null, high) = survey(buf);
                        ascii = !high;
                        binary = null;
                        if binary && o.binary == Binary::Skip {
                            // What was found before the NUL does not count.
                            self.matched = matched;
                            count = 0;
                            break 'records;
                        }
                    }
                }
                // Leave a partial record for the original assembler.
                if fresh && len == 0 && (!binary || o.count) {
                    fresh = false;
                    if let Some(re) = lines {
                        // A NUL can have ended the record before within the last, partial line.
                        let mut block = &buf[..buf.len().saturating_sub(partial)];
                        if binary {
                            ends_for_nulls(block, &mut copy);
                            block = &copy;
                        }
                        if !block.is_empty() {
                            let check = detect && !binary && !ascii && o.charset == Charset::Utf8;
                            let (number, printer) = (&mut number, &mut printer);
                            let hits = if !ordinary || printer.first {
                                scan_lines(re, block, check, number, printer)?
                            } else if o.only {
                                scan_matches(re, block, check, number, printer)?
                            } else if o.context {
                                let (history, trailing) = (&mut history, &mut trailing);
                                scan_nearby(re, block, check, number, printer, history, trailing)?
                            } else {
                                scan_lines(re, block, check, number, printer)?
                            };
                            self.matched |= hits != 0;
                            count += hits;
                            if hits != 0 && printer.first {
                                break 'records;
                            }
                            let used = block.len();
                            input.consume(used);
                            inspected -= used;
                            continue 'records;
                        }
                    }
                }
                if let Some(re) = skip.filter(|_| near == 0 && trailing == 0) {
                    let block = &buf[..buf.len().saturating_sub(partial)];
                    if len == 0 && !binary && !block.is_empty() {
                        let line = re.line(block, 0)?;
                        let (start, end) =
                            line.map_or((block.len(), block.len()), |r| (r.start, r.end + 1));
                        let start = step_back(&block[..start], o.before);
                        if start > 0 {
                            number += newlines(&block[..start]);
                            offset += start as u64;
                            input.consume(start);
                            inspected -= start;
                            near = end - start;
                            continue;
                        }
                        near = end;
                    }
                }
                if let Some(re) = skip_binary.filter(|_| binary && len == 0 && near == 0) {
                    ends_for_nulls(&buf[..buf.len().saturating_sub(partial)], &mut copy);
                    if !copy.is_empty() {
                        let line = re.line(&copy, 0)?;
                        let (start, end) =
                            line.map_or((copy.len(), copy.len()), |r| (r.start, r.end + 1));
                        near = end - start;
                        if start > 0 {
                            offset += start as u64;
                            input.consume(start);
                            inspected -= start;
                            continue;
                        }
                    }
                }
                // A sparse extent can contain millions of identical empty records.
                if binary && bytes.is_empty() && buf[0] == 0 {
                    repeats = buf.iter().take_while(|&&b| b == 0).count();
                    input.consume(repeats);
                    inspected = inspected.saturating_sub(repeats);
                    len += repeats;
                    break;
                }
                let end = buf.iter().position(|&b| b == o.delim || binary && b == 0);
                let n = end.unwrap_or(buf.len());
                bytes.extend_from_slice(&buf[..n]);
                let used = n + usize::from(end.is_some());
                inspected = inspected.saturating_sub(used);
                input.consume(used);
                len += used;
                if end.is_some() {
                    break;
                }
            }
            near = near.saturating_sub(len);
            number += 1;
            let mut row = Row {
                bytes,
                line: number,
                offset,
                hits: Vec::new(),
            };
            offset += len as u64;
            let hits = self
                .search
                .spans(&row.bytes, ordinary && (o.only || o.color))
                .map_err(io::Error::other)?;
            // After -m, finish the trailing window without counting another
            // selection or extending the window on a matching context row.
            let selected = count < limit && hits.is_some() != o.invert;
            // What matches after the last selected line is context like any other.
            if selected || o.invert {
                row.hits = hits.unwrap_or_default();
            }
            if selected {
                self.matched = true;
                count += repeats.min(limit - count);
                if count == limit {
                    resume = Some(offset)
                }
                if printer.first {
                    break;
                }
                if !ordinary {
                    continue;
                }
                if binary {
                    printer.suppressed = true;
                    *printer.printed = true;
                    break;
                }
                for prior in history.drain(..) {
                    printer.row(&prior, false)?
                }
                printer.row(&row, true)?;
                trailing = o.after;
            } else if binary {
                trailing = 0;
            } else if trailing > 0 {
                printer.row(&row, false)?;
                trailing -= 1;
            } else if ordinary && o.before > 0 {
                if history.len() == o.before {
                    history.pop_front();
                }
                history.push_back(row);
            }
        }
        if let (Some(start), Some(end)) = (start, resume) {
            input.file.seek(SeekFrom::Start(start + end))?;
        }
        self.room = input.buffer;
        if printer.suppressed && o.binary == Binary::Detect {
            printer.out.flush()?;
            report(tr!("%s: binary file matches", shown(name.text())));
        }
        // As in the original, the count or the name comes after the message.
        let failed = read_error.is_some();
        if let (Some(e), false) = (read_error, self.opts.silent) {
            report_error(name.text(), &e);
        }
        printer.summary(count)?;
        self.failed |= failed;
        Ok(())
    }
}

pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    run_with_args("grep", env!("CARGO_PKG_VERSION"), argv)
}

pub fn run_with_args(
    name: &str,
    version: &str,
    argv: impl Iterator<Item = std::ffi::OsString>,
) -> ExitCode {
    bu_messages::begin(&["grep"]);
    let diag = Diagnostics("grep");
    if let Err(e) = bu_sys::default_sigpipe() {
        return diag.error(e, TROUBLE);
    }
    let mut o = match Options::parse(name, &options::arguments(argv.skip(1))) {
        Ok(o) => o,
        Err(options::ParseError::File(path, e)) => {
            report_error(&path, &e);
            return TROUBLE.into();
        }
        Err(options::ParseError::Usage) => {
            options::usage().tell_line();
            return TROUBLE.into();
        }
        Err(options::ParseError::Trouble(e)) => return diag.error(e, TROUBLE),
        Err(options::ParseError::Directory(value)) => {
            let is_unknown = !matches!(value.as_bytes(), b"" | b"r" | b"re");
            let mut message = bu_choice::refusal(is_unknown, &value, "--directories");
            for word in ["read", "recurse", "skip"] {
                message = message + "\n  - " + bu_quote::marked(word);
            }
            return diag.error(text!("%s\n%s", message, options::usage()), 1);
        }
    };
    match o.mode {
        '?' => return diag.help(options::HELP, 0),
        'V' => return Diagnostics(name).version(version, 0),
        _ => {}
    }
    if o.list != Some(false)
        && (o.max == Some(0)
            || !o.invert && o.patterns.is_empty()
            || o.invert
                && !o.exact
                && !o.word
                && !o.patterns.is_empty()
                && o.patterns.iter().all(Vec::is_empty))
    {
        return ExitCode::FAILURE;
    }
    o.unseen = unseen().unwrap_or(false);
    let search = match Search::new(&o) {
        Ok(s) => s,
        Err(e) => return diag.error(e, TROUBLE),
    };
    let mut status = 1;
    let result = bu_diag::stdout(|out| {
        let mut state = Run {
            opts: &o,
            search,
            output: io::stdout()
                .as_fd()
                .try_clone_to_owned()
                .ok()
                .and_then(|fd| identity(&File::from(fd).metadata().ok()?)),
            palette: Palette::new(o.color),
            out,
            matched: false,
            failed: false,
            printed: false,
            room: Vec::new(),
        };
        for file in &o.files {
            state.operand(file)?;
            if o.quiet && state.matched {
                break;
            }
        }
        status = if o.quiet && state.matched {
            0
        } else if state.failed {
            TROUBLE
        } else {
            u8::from(!state.matched)
        };
        Ok(())
    });
    match result {
        Ok(()) => status.into(),
        Err(e) if e.get_ref().is_some() => diag.error(e, TROUBLE),
        Err(e) => diag.error(bu_diag::write_failure(&e), TROUBLE),
    }
}
