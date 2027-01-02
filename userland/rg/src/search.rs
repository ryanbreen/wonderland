//! The search of one file after the other by a thread.
use super::{
    ahead::{self, Want},
    decode,
    matcher::{Captures, Finder},
    options::{Binary, Encoding, Mode, Options},
    output::Writer,
    print::{json_begin, json_lines, line_before, shows_lines, Lines, Look, Stats},
    reason, Shared,
};
use bu_bytes::{count_byte, find_byte, find_last_byte};
use bu_ignore::walk::{Found, Kind, Next, Trouble, Visit};
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    ops::{ControlFlow, Range},
    os::unix::fs::MetadataExt,
    sync::{atomic::Ordering, Arc},
    time::Instant,
};

/// As many bytes are read at once.
const BLOCK: usize = 1 << 16;
/// The mark of an encoding has no more bytes.
const MARK: usize = 3;

/// How the end of the search in a file came.
type Flow = Result<ControlFlow<()>, String>;
const GO: Flow = Ok(ControlFlow::Continue(()));
const STOP: Flow = Ok(ControlFlow::Break(()));

/// What a file with a NUL does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Nul {
    /// Nothing.
    Text,
    /// It ends the search.
    Quit,
    /// It ends a line, and the first match is all that is shown.
    Tell,
    /// The same, for a file that is looked at as a whole: only its start and what is shown
    /// is looked through.
    Look,
}

/// Where the search in a file is.
#[derive(Default)]
struct State {
    /// The place in the file of the first byte that is in memory.
    base: u64,
    /// The number of the line that starts at COUNTED.
    row: u64,
    counted: usize,
    /// The end of the last line that was shown.
    shown: Option<u64>,
    /// So many lines after a match are still to be shown.
    after: usize,
    /// Lines, or groups of them, with a match.
    lines: u64,
    hits: u64,
    /// The lines of all groups.
    rows: u64,
    /// Where the search ended before the end of the file.
    stopped: Option<u64>,
    /// No more matches are wanted, but lines after the last.
    full: bool,
    /// Where the first NUL is.
    binary: Option<u64>,
    /// The file ended early for it.
    quit: bool,
    began: bool,
    /// Where the last line got an end that the file does not have.
    capped: Option<usize>,
    /// What one match over the ends of lines left.
    next: Option<(Range<usize>, Captures)>,
    last: Option<usize>,
    done: bool,
    /// The file has a match, if it can be read to its end.
    told: bool,
}

pub struct Worker<'a> {
    shared: &'a Shared<'a>,
    finder: Finder,
    pub writer: Writer<'a>,
    buffer: Vec<u8>,
    hits: Vec<Range<usize>>,
    /// The groups of each, for -r.
    groups: Vec<Captures>,
    state: State,
    /// Another program makes the text, and its end tells whether that went well.
    made: bool,
    /// The file may be what standard output goes to. Its first match asks.
    unsure: bool,
    asked: Option<Arc<File>>,
    pub stats: Stats,
}

impl<'a> Worker<'a> {
    pub fn new(shared: &'a Shared<'a>, finder: Finder, writer: Writer<'a>) -> Self {
        Self {
            shared,
            finder,
            writer,
            buffer: vec![0; BLOCK],
            hits: Vec::new(),
            groups: Vec::new(),
            state: State::default(),
            made: false,
            unsure: false,
            asked: None,
            stats: Stats::default(),
        }
    }

    fn o(&self) -> &'a Options {
        self.shared.look.o
    }

    fn fail(&self, message: &str) {
        self.shared.fail(message);
    }

    /// Search the file that was FOUND.
    fn file(&mut self, found: &Found) {
        let wrong = |error: io::Error| format!("{}: {}", String::from_utf8_lossy(found.path), reason(&error));
        let searched = &self.shared.searched;
        let file = match found.open() {
            Ok(file) => file,
            Err(error) => {
                searched.store(true, Ordering::Relaxed);
                return self.fail(&wrong(error));
            }
        };
        // What was found in a tree is not looked for where it is written to.
        let unsure = found.depth > 0 && self.shared.output.is_some();
        let late = unsure && self.asks_late();
        if unsure && !late && self.is_output(&file).is_some() {
            return;
        }
        if let Some(most) = self.o().size.filter(|_| found.depth > 0) {
            if file.metadata().is_ok_and(|data| data.len() > most) {
                return;
            }
        }
        if !searched.load(Ordering::Relaxed) {
            searched.store(true, Ordering::Relaxed);
        }
        self.unsure = late;
        if let Err(message) = self.input(file, Some(found.path), found.depth == 0) {
            self.fail(&message);
        }
        (self.unsure, self.asked) = (false, None);
    }

    /// Whether a file does nothing before its first match, so that only then it needs to be
    /// known if it is the output. That is much faster for files without one.
    fn asks_late(&self) -> bool {
        let o = self.o();
        let calm = !self.shared.counts && !self.shared.multiline && !o.passthru && !o.zip && o.pre.is_none();
        calm && matches!(o.mode, Mode::Standard | Mode::With)
    }

    /// How long FILE is, if it is what standard output goes to.
    fn is_output(&self, file: &File) -> Option<u64> {
        let own = self.shared.output?;
        let data = file.metadata().ok()?;
        (own == (data.dev(), data.ino())).then_some(data.len())
    }

    /// Search FILE, which the user calls PATH and may have named. Without a PATH it is standard
    /// input.
    pub fn input(&mut self, file: File, path: Option<&[u8]>, named: bool) -> Result<(), String> {
        self.state = State::default();
        self.made = false;
        let result = self.source(file, path, named);
        if result.is_ok() && self.state.told {
            self.shared.matched.store(true, Ordering::Relaxed);
        }
        result
    }

    fn source(&mut self, file: File, own: Option<&[u8]>, named: bool) -> Result<(), String> {
        let o = self.o();
        let path = own.unwrap_or(b"<stdin>");
        let wrong = |error: io::Error| format!("{}: {}", String::from_utf8_lossy(path), reason(&error));
        let nul = |mapped: bool| match o.binary {
            _ if o.null_data => Nul::Text,
            Binary::Text => Nul::Text,
            _ if mapped => Nul::Look,
            Binary::Auto if !named => Nul::Quit,
            _ => Nul::Tell,
        };
        if let Some(pre) = o.pre.as_ref().filter(|_| own.is_some_and(|path| self.shared.prepares(path))) {
            self.made = true;
            let mut reader = decode::Prepared::new(pre, path, file).map_err(wrong)?;
            let result = self.coded(&mut reader, path, nul(false));
            let end = reader.end(false);
            result?;
            return end.map_err(wrong);
        }
        if let Some(packed) = decode::packed(path).filter(|_| o.zip) {
            self.made = true;
            let mut reader = decode::open(packed, file).map_err(wrong)?;
            return self.coded(&mut reader, path, nul(false));
        }
        let mut file = Arc::new(file);
        if self.unsure {
            self.asked = Some(Arc::clone(&file));
        }
        let nul = nul(named && own.is_some() && self.shared.mapped);
        if let Some(length) = named.then(|| self.is_output(&file)).flatten() {
            // It grows with each line that is shown.
            let start = file.stream_position().unwrap_or(0);
            return self.coded(&mut file.take(length.saturating_sub(start)), path, nul);
        }
        if nul != Nul::Quit && nul != Nul::Tell {
            if let Some(start) = self.divides(&file) {
                let size = file.metadata().map_or(0, |data| data.len().saturating_sub(start));
                let (helpers, part) = ahead::share(size, self.shared.helpers);
                if self.parts(&file, (start, helpers, part), path, nul)? {
                    return Ok(());
                }
            }
        }
        if self.shared.multiline {
            if let Some(start) = self.is_large(&file) {
                let head = ahead::fill(&file, start, self.shared.helpers, &mut self.buffer);
                // What has come to the file since then is read after it.
                file.seek(SeekFrom::Start(start + head as u64)).map_err(wrong)?;
                return self.text(&mut file, (head, head), path, nul);
            }
        }
        self.coded(&mut file, path, nul)
    }

    /// Where in FILE its text starts, if many threads search parts of it.
    fn divides(&self, file: &File) -> Option<u64> {
        let o = self.o();
        let shared = self.shared;
        let lines = o.invert || o.passthru || o.stop || o.before > 0;
        if shared.multiline || lines {
            return None;
        }
        self.is_large(file)
    }

    /// Where in FILE its text starts, if it is worth many threads: it is large, the only one, and
    /// has no mark of an encoding.
    fn is_large(&self, mut file: &File) -> Option<u64> {
        let o = self.o();
        if !self.shared.lone || self.shared.helpers < 2 {
            return None;
        }
        // Some of it may have been read by others before.
        let at = file.stream_position().ok()?;
        let mut start = [0; 3];
        let large = |data: std::fs::Metadata| data.is_file() && data.len() >= ahead::LEAST + at;
        let divides = file.metadata().is_ok_and(large)
            && !matches!(o.encoding, Encoding::Named(_))
            && std::os::unix::fs::FileExt::read_exact_at(file, &mut start, at).is_ok()
            && (o.encoding == Encoding::None
                || !matches!(start, [0xef, 0xbb, 0xbf] | [0xff, 0xfe, _] | [0xfe, 0xff, _]));
        divides.then_some(at)
    }

    /// Search FILE from START on by parts, of which other threads have found the lines. Without
    /// any other thread nothing was done.
    fn parts(
        &mut self,
        mut file: &File,
        (start, helpers, part): (u64, usize, usize),
        path: &[u8],
        nul: Nul,
    ) -> Result<bool, String> {
        let shared = self.shared;
        let began = shared.counts.then(|| (Instant::now(), self.writer.made()));
        let o = self.o();
        self.state = State {
            row: 1,
            ..State::default()
        };
        let want = Want {
            end: shared.look.end,
            rows: shared.look.numbers || o.mode == Mode::Json,
            count: o.mode == Mode::Count && o.most.is_none() && !o.quiet && !shared.counts,
            start,
            part,
        };
        // The line that goes from one part into the next.
        let (mut line, mut line_at) = (Vec::new(), 0);
        let read = ahead::search(file, shared.plan, want, helpers, |base, part| {
            let data = &part.data[..part.len];
            if base == 0 && nul == Nul::Look {
                let at = find_byte(&data[..data.len().min(BLOCK)], 0);
                self.state.binary = at.map(|at| at as u64);
            }
            if part.whole.end == 0 {
                line.extend_from_slice(data);
            } else {
                line.extend_from_slice(&data[..part.whole.start]);
                if self.piece(&line, line_at, path, nul)?.is_break() {
                    return Ok(false);
                }
                self.state.base = base;
                self.state.lines += part.count.unwrap_or(0) as u64;
                let row = self.state.row;
                let mut at = part.whole.start;
                self.state.counted = at;
                for hit in &part.hits {
                    // The lines after a match may be asked for.
                    if at < hit.line.start && self.missed(data, at..hit.line.start, path, nul)?.is_break() {
                        return Ok(false);
                    }
                    at = hit.line.end;
                    self.state.row = row + hit.row as u64;
                    self.state.counted = hit.line.start;
                    if shared.look.hits {
                        self.note(&data[hit.line.start..hit.line.end - 1], true)?;
                    }
                    if self.hit(data, hit.line.clone(), path, nul)?.is_break() {
                        return Ok(false);
                    }
                }
                if let Some(error) = &part.error {
                    return Err(error.clone());
                }
                if at < part.whole.end && self.missed(data, at..part.whole.end, path, nul)?.is_break() {
                    return Ok(false);
                }
                self.state.row = row + part.rows as u64;
                line.clear();
                line.extend_from_slice(&data[part.whole.end..]);
                line_at = base + part.whole.end as u64;
            }
            if part.len < want.part && !line.is_empty() {
                line.push(want.end);
                self.state.capped = Some(line.len());
                return Ok(self.piece(&line, line_at, path, nul)?.is_continue());
            }
            Ok(true)
        })
        .map_err(|error| format!("{}: {error}", String::from_utf8_lossy(path)))?;
        let Some(read) = read else {
            return Ok(false);
        };
        // Who reads on after this finds what is behind the parts.
        let _ = file.seek(SeekFrom::Start(start + read));
        self.end(path, nul);
        if let Some((began, made)) = began {
            self.sum(began, made, read, path, nul);
        }
        self.writer.end();
        Ok(true)
    }

    /// Search BLOCK, a line that starts at BASE in the file.
    fn piece(&mut self, block: &[u8], base: u64, path: &[u8], nul: Nul) -> Flow {
        (self.state.base, self.state.counted) = (base, 0);
        let flow = self.lines(block, 0, path, nul)?;
        self.count_to(block, block.len());
        self.state.counted = 0;
        Ok(flow)
    }

    /// Search what READER gives, in the encoding that it has.
    fn coded<R: Read>(&mut self, reader: &mut R, path: &[u8], nul: Nul) -> Result<(), String> {
        let wrong = |error: io::Error| format!("{}: {}", String::from_utf8_lossy(path), reason(&error));
        let o = self.o();
        // What can be the mark of an encoding can come in pieces. Nothing else is waited for.
        let marks = [&b"\xef\xbb\xbf"[..], b"\xff\xfe", b"\xfe\xff"];
        let mut head = 0;
        while marks.iter().any(|mark| head < mark.len() && mark.starts_with(&self.buffer[..head])) {
            match read(reader, &mut self.buffer[head..BLOCK]).map_err(wrong)? {
                0 => break,
                n => head += n,
            }
        }
        let start = &self.buffer[..head];
        let charset = match &o.encoding {
            Encoding::None => None,
            _ if start.starts_with(b"\xef\xbb\xbf") => {
                self.buffer.copy_within(3..head, 0);
                head -= 3;
                let nul = if nul == Nul::Look { Nul::Tell } else { nul };
                // Nothing is the end only where a read gave nothing.
                if head == 0 {
                    head = read(reader, &mut self.buffer[..BLOCK]).map_err(wrong)?;
                }
                return self.text(reader, (head, head), path, nul);
            }
            _ if start.starts_with(b"\xff\xfe") => decode::known("utf-16le").map(|set| (set, 2)),
            _ if start.starts_with(b"\xfe\xff") => decode::known("utf-16be").map(|set| (set, 2)),
            Encoding::Named(name) => decode::known(name).map(|set| (set, 0)),
            Encoding::Auto => None,
        };
        // What is made from the file is not looked at as a whole.
        let nul = if charset.is_some() && nul == Nul::Look { Nul::Tell } else { nul };
        match charset {
            Some((set, mark)) if !matches!(set, bu_locale::charset::Charset::Utf8) => {
                let head = self.buffer[mark..head].to_vec();
                let mut reader = decode::Recoded::new(reader, head, set);
                let head = read(&mut reader, &mut self.buffer[..BLOCK]).map_err(wrong)?;
                self.text(&mut reader, (head, head), path, nul)
            }
            _ => {
                // The lines in these bytes are searched before a NUL behind them is seen.
                let first = if nul == Nul::Look { head } else { head.min(MARK) };
                self.text(reader, (head, first), path, nul)
            }
        }
    }

    /// Search a text that starts with HEAD bytes in the buffer, of which the FIRST count as read
    /// before the others.
    fn text<R: Read>(
        &mut self,
        reader: &mut R,
        (head, first): (usize, usize),
        path: &[u8],
        nul: Nul,
    ) -> Result<(), String> {
        let start = self.shared.counts.then(Instant::now);
        self.state = State {
            row: 1,
            ..State::default()
        };
        let mut buffer = std::mem::take(&mut self.buffer);
        let made = self.writer.made();
        let mut searched = 0;
        let result = match self.shared.multiline {
            true => self.whole(reader, &mut buffer, head, path, nul, &mut searched),
            false => self.blocks(reader, &mut buffer, (head, first), path, nul, &mut searched),
        };
        buffer.resize(BLOCK.max(buffer.len().min(1 << 20)), 0);
        self.buffer = buffer;
        if result.is_ok() {
            self.end(path, nul);
        }
        if let Some(start) = start.filter(|_| result.is_ok()) {
            self.sum(start, made, searched, path, nul);
        }
        self.writer.end();
        result
    }

    /// Add what the search of a file came to, which began at START, when MADE bytes had been
    /// written.
    fn sum(&mut self, start: Instant, made: i64, searched: u64, path: &[u8], nul: Nul) {
        let now = Stats {
            nanos: start.elapsed().as_nanos(),
            searches: 1,
            with: u64::from(self.state.lines > 0),
            searched: match (self.state.stopped, self.state.binary) {
                (Some(at), _) => at,
                (None, Some(at)) if nul == Nul::Look => at,
                _ => searched,
            },
            printed: match shows_lines(self.o().mode) {
                true => (self.writer.made() - made).max(0) as u64,
                false => 0,
            },
            lines: self.state.rows,
            hits: self.state.hits,
        };
        // The messages tell of no file without a match.
        if self.o().mode != Mode::Json || self.o().quiet || self.state.began {
            self.stats.add(&now);
        }
        if self.o().mode == Mode::Json && self.state.began {
            now.json_end(&mut self.writer.text, path, self.state.binary);
        }
    }

    /// Search a block after the other.
    fn blocks<R: Read>(
        &mut self,
        reader: &mut R,
        buffer: &mut Vec<u8>,
        (head, first): (usize, usize),
        path: &[u8],
        nul: Nul,
        searched: &mut u64,
    ) -> Result<(), String> {
        let failed = |error: String| format!("{}: {error}", String::from_utf8_lossy(path));
        let wrong = |error: io::Error| failed(reason(&error));
        let end = self.shared.look.end;
        let before = self.o().before;
        // The bytes in memory, and how many of them were searched.
        let (mut filled, mut from) = (head, 0);
        let mut new = 0..head;
        // The first bytes go alone only where that makes a difference.
        let has = |range: Range<usize>, byte| find_byte(&buffer[range], byte).is_some();
        let mut waiting = 0;
        if nul != Nul::Text && first < head && has(0..first, end) && has(first..head, 0) {
            (filled, new, waiting) = (first, 0..first, head - first);
        }
        loop {
            let fresh = &mut buffer[new.clone()];
            let ended = fresh.is_empty();
            if nul != Nul::Text && (nul != Nul::Look || self.state.base == 0 && new.start == 0) {
                if let Some(at) = find_byte(fresh, 0) {
                    let at = self.state.base + (new.start + at) as u64;
                    if nul == Nul::Quit {
                        self.state.binary = Some(at);
                        self.state.quit = true;
                        return Ok(());
                    }
                    self.state.binary.get_or_insert(at);
                    if nul == Nul::Tell {
                        for b in fresh.iter_mut().filter(|b| **b == 0) {
                            *b = end;
                        }
                    }
                }
            }
            *searched += fresh.len() as u64;
            let mut upto = match find_last_byte(&buffer[new.clone()], end) {
                Some(last) => new.start + last + 1,
                None => from,
            };
            if ended && filled > from {
                // The last line gets an end like all others.
                if filled == buffer.len() {
                    buffer.push(end);
                } else {
                    buffer[filled] = end;
                }
                filled += 1;
                upto = filled;
                self.state.capped = Some(filled);
            }
            if upto > from {
                if self.lines(&buffer[..upto], from, path, nul).map_err(failed)?.is_break() {
                    return Ok(());
                }
                from = upto;
            }
            if ended {
                return Ok(());
            }
            // Keep the lines that may be shown before the next match.
            let mut keep = from;
            if before > 0 {
                let base = self.state.base;
                let floor = self.state.shown.map_or(0, |shown| shown.saturating_sub(base) as usize);
                for _ in 0..before {
                    match line_before(buffer, keep, floor, end) {
                        Some(start) => keep = start,
                        None => break,
                    }
                }
            }
            // Moving little is better than reading little.
            if keep > 0 && waiting == 0 && (keep == filled || buffer.len() - filled < BLOCK) {
                self.count_to(buffer, keep);
                self.state.counted -= keep;
                buffer.copy_within(keep..filled, 0);
                self.state.base += keep as u64;
                filled -= keep;
                from -= keep;
            }
            if buffer.len() - filled < BLOCK / 2 {
                let size = buffer.len() * 2;
                buffer.resize(size, 0);
            }
            let room = buffer.len().min(filled + BLOCK);
            let n = match std::mem::take(&mut waiting) {
                0 => read(reader, &mut buffer[filled..room]).map_err(wrong)?,
                n => n,
            };
            new = filled..filled + n;
            filled += n;
        }
    }

    /// Search all of the text at once, for matches that go over the end of a line.
    fn whole<R: Read>(
        &mut self,
        reader: &mut R,
        buffer: &mut Vec<u8>,
        head: usize,
        path: &[u8],
        nul: Nul,
        searched: &mut u64,
    ) -> Result<(), String> {
        let failed = |error: String| format!("{}: {error}", String::from_utf8_lossy(path));
        buffer.truncate(head);
        reader.read_to_end(buffer).map_err(|error| failed(reason(&error)))?;
        *searched = buffer.len() as u64;
        if nul != Nul::Text {
            let look = match nul {
                Nul::Tell => &buffer[..],
                _ => &buffer[..buffer.len().min(BLOCK)],
            };
            if let Some(at) = find_byte(look, 0) {
                self.state.binary = Some(at as u64);
                if nul == Nul::Quit {
                    self.state.quit = true;
                    return Ok(());
                }
            }
        }
        if buffer.is_empty() {
            return Ok(());
        }
        self.lines(buffer, 0, path, nul).map_err(failed).map(drop)
    }

    /// Search the lines of BLOCK from FROM on.
    fn lines(&mut self, block: &[u8], from: usize, path: &[u8], nul: Nul) -> Flow {
        let o = self.o();
        let simple = !self.shared.look.hits && !self.state.full && !o.passthru;
        if simple && self.state.after == 0 && !shows_lines(o.mode) && !self.shared.multiline {
            if o.mode == Mode::Count && o.most.is_none() && !o.stop && !o.quiet {
                if let Some(count) = self.finder.count(&block[from..])? {
                    self.state.lines += match o.invert {
                        true => count_byte(&block[from..], self.shared.look.end) - count,
                        false => count,
                    } as u64;
                    return GO;
                }
            }
        }
        let mut at = from;
        while at < block.len() {
            let found = self.next(block, at)?;
            let gap = found.as_ref().map_or(block.len(), |lines| lines.start);
            if o.invert {
                while at < gap {
                    let end = self.end_of(block, at);
                    if self.hit(block, at..end, path, nul)?.is_break() {
                        return STOP;
                    }
                    at = end;
                }
                if let Some(lines) = &found {
                    if self.missed(block, lines.clone(), path, nul)?.is_break() {
                        return STOP;
                    }
                }
            } else {
                if at < gap && self.missed(block, at..gap, path, nul)?.is_break() {
                    return STOP;
                }
                if let Some(lines) = &found {
                    if self.hit(block, lines.clone(), path, nul)?.is_break() {
                        return STOP;
                    }
                }
            }
            at = found.map_or(block.len(), |lines| lines.end);
        }
        GO
    }

    /// The end of the line that starts at AT, behind what ends it.
    fn end_of(&self, block: &[u8], at: usize) -> usize {
        let end = find_byte(&block[at..], self.shared.look.end);
        end.map_or(block.len(), |end| at + end + 1)
    }

    /// The next lines with a match, whole. The matches are noted if they matter.
    fn next(&mut self, block: &[u8], at: usize) -> Result<Option<Range<usize>>, String> {
        if self.shared.multiline {
            return self.next_group(block);
        }
        let Some(line) = self.finder.line(block, at)? else {
            return Ok(None);
        };
        if self.shared.look.hits && !self.o().invert {
            let ended = !self.state.cut(line.end + 1);
            self.note(&block[line.clone()], ended)?;
        }
        Ok(Some(line.start..line.end + 1))
    }

    /// Note the matches in TEXT, which is a line without its end, or lines without the last
    /// one's. ENDED says that there is one.
    fn note(&mut self, text: &[u8], ended: bool) -> Result<(), String> {
        self.hits.clear();
        self.groups.clear();
        let asked = self.shared.look.replace.is_some();
        let (mut from, mut last) = (0, None);
        // Behind a last line that has no end is no place for a match.
        let most = text.len() + usize::from(ended);
        while let Some((hit, groups)) = self.finder.next(text, from, last, asked)? {
            (from, last) = (hit.end, Some(hit.end));
            if hit.start >= most {
                break;
            }
            self.hits.push(hit);
            if asked {
                self.groups.push(groups);
            }
            if from > text.len() {
                break;
            }
        }
        Ok(())
    }

    /// The next lines that matches over the ends of lines have parts of.
    fn next_group(&mut self, text: &[u8]) -> Result<Option<Range<usize>>, String> {
        self.hits.clear();
        self.groups.clear();
        let asked = self.shared.look.replace.is_some();
        let line_end = self.shared.look.end;
        let mut group: Option<Range<usize>> = None;
        loop {
            let hit = match self.state.next.take() {
                Some(hit) => Some(hit),
                None if self.state.done => None,
                None => {
                    let from = self.state.last.unwrap_or(0);
                    let hit = self.finder.search(text, from, asked)?;
                    // There is no line behind the last one.
                    hit.filter(|(hit, _)| hit.start < text.len() || !text.ends_with(&[line_end]))
                }
            };
            let Some((hit, groups)) = hit else {
                self.state.done = true;
                break;
            };
            let start = find_last_byte(&text[..hit.start], line_end).map_or(0, |i| i + 1);
            let end = match hit.is_empty() || text[hit.end - 1] != line_end {
                true => self.end_of(text, hit.end),
                false => hit.end,
            };
            self.state.last = Some(hit.end + usize::from(hit.is_empty()));
            let behind = self.hits.last().is_some_and(|last| last.end == hit.start);
            match &mut group {
                None => group = Some(start..end),
                Some(group) if start <= group.end => group.end = group.end.max(end),
                Some(_) => {
                    self.state.next = Some((hit, groups));
                    break;
                }
            }
            // An empty match right behind another is none, but its line is shown.
            if hit.start < text.len() && !(hit.is_empty() && behind) {
                self.hits.push(hit);
                if asked {
                    self.groups.push(groups);
                }
            }
        }
        if let Some(group) = &group {
            for hit in &mut self.hits {
                *hit = hit.start - group.start..hit.end - group.start;
            }
        }
        Ok(group)
    }

    /// Count the lines up to AT, where one starts.
    fn count_to(&mut self, block: &[u8], at: usize) {
        if self.shared.look.numbers || self.o().mode == Mode::Json {
            let end = self.shared.look.end;
            let from = self.state.counted.min(at);
            self.state.row += count_byte(&block[from..at], end) as u64;
        }
        self.state.counted = at;
    }

    /// Say that lines are missing between the last that was shown and the one at START.
    fn separate(&mut self, start: u64) {
        let gap = self.state.shown.is_some_and(|shown| shown != start);
        if gap && self.shared.context && self.o().mode == Mode::Standard {
            if let Some(separator) = &self.o().separator {
                self.writer.text.extend_from_slice(separator);
                self.shared.look.finish(&mut self.writer.text, false);
            }
        }
    }

    /// Whether a NUL in LINES, which are to be shown, ends the search. The start of a file that
    /// is looked at as a whole was looked through before.
    fn sees_nul(&mut self, block: &[u8], lines: Range<usize>, nul: Nul) -> bool {
        let later = nul == Nul::Look || nul == Nul::Quit && self.shared.multiline;
        if !later || self.state.binary.is_some() {
            return false;
        }
        if let Some(at) = find_byte(&block[lines.clone()], 0) {
            self.state.binary = Some(self.state.base + (lines.start + at) as u64);
            self.state.stopped = self.state.binary;
            self.state.quit = nul == Nul::Quit;
            return true;
        }
        false
    }

    /// Count LINES, which have a match.
    fn count(&mut self, block: &[u8], lines: &Range<usize>) {
        self.state.lines += 1;
        if !self.o().invert {
            self.state.hits += self.hits.len() as u64;
        }
        if self.shared.counts {
            let rows = count_byte(&block[lines.start..lines.end - 1], self.shared.look.end);
            self.state.rows += 1 + rows as u64;
        }
    }

    /// Show LINES of BLOCK.
    fn show(
        &mut self,
        block: &[u8],
        lines: Range<usize>,
        path: &[u8],
        is_match: bool,
    ) -> Result<(), String> {
        let shared = self.shared;
        let o = self.o();
        if o.invert && !is_match && shared.look.hits {
            let ended = block[lines.end - 1] == shared.look.end && !self.state.cut(lines.end);
            let text = block[lines.clone()].strip_suffix(&[shared.look.end]);
            self.note(text.unwrap_or(&block[lines.clone()]), ended)?;
        }
        if !std::mem::replace(&mut self.state.began, true) {
            self.writer.begin();
            if o.mode == Mode::Json {
                json_begin(&mut self.writer.text, path);
            } else if shared.look.heading {
                shared.look.title(&mut self.writer.text, path);
            }
        }
        let start = self.state.base + lines.start as u64;
        self.separate(start);
        self.count_to(block, lines.start);
        let hits = match is_match != o.invert && shared.look.hits {
            true => &self.hits[..],
            false => &[],
        };
        let mut text = &block[lines.clone()];
        // The end that the last line did not have is no part of it.
        if self.state.cut(lines.end) {
            text = &text[..text.len() - 1];
        }
        let lines_shown = Lines {
            text,
            whole: (block, lines.start),
            number: self.state.row,
            offset: start,
            hits,
            groups: &self.groups,
            is_match,
        };
        match o.mode {
            Mode::Json => json_lines(&mut self.writer.text, path, &lines_shown, o.numbers != Some(false)),
            _ => shared.look.show(&mut self.writer.text, path, &lines_shown, &self.finder),
        }
        self.state.shown = Some(self.state.base + lines.end as u64);
        self.writer.line();
        Ok(())
    }

    /// LINES have a match, or with -v none.
    fn hit(&mut self, block: &[u8], lines: Range<usize>, path: &[u8], nul: Nul) -> Flow {
        let o = self.o();
        if self.asked.take().is_some_and(|file| self.is_output(&file).is_some()) {
            return STOP;
        }
        if !shows_lines(o.mode) && nul == Nul::Quit && self.sees_nul(block, lines.clone(), nul) {
            return STOP;
        }
        if o.most.is_some_and(|most| most <= self.state.lines + 1) {
            self.state.stopped = Some(match nul {
                _ if nul == Nul::Look || self.shared.multiline => {
                    let end = lines.end - usize::from(self.state.cut(lines.end));
                    self.state.base + end as u64
                }
                _ => self.state.base,
            });
        }
        if self.state.full {
            if self.state.after == 0 {
                return STOP;
            }
            self.state.after -= 1;
            self.count(block, &lines);
            self.show(block, lines, path, true)?;
            if self.state.after == 0 {
                return STOP;
            }
            return GO;
        }
        let shows = shows_lines(o.mode) && !o.quiet;
        if self.shared.multiline && !shows && !o.invert && self.hits.is_empty() {
            return GO;
        }
        let quits = nul == Nul::Quit && find_byte(&block[lines.clone()], 0).is_some();
        if !quits {
            self.count(block, &lines);
        }
        if !shows {
            let enough = match o.mode {
                Mode::Without if self.made => false,
                Mode::Json => false,
                Mode::Count | Mode::CountMatches if !o.quiet => false,
                _ => !self.shared.counts,
            };
            // Where a match can have many lines, not they but the matches are counted.
            let count = match o.mode {
                Mode::Count | Mode::CountMatches if self.shared.multiline && !o.invert => self.state.hits,
                _ => self.state.lines,
            };
            if enough || o.most.is_some_and(|most| most <= count) {
                return STOP;
            }
            return GO;
        }
        // Of a binary file no lines are shown.
        let binary = self.state.binary.is_some() && o.mode == Mode::Standard;
        if o.before > 0 && !binary {
            let base = self.state.base;
            let floor = self.state.shown.map_or(0, |shown| shown.saturating_sub(base) as usize);
            let mut start = lines.start;
            for _ in 0..o.before {
                match line_before(block, start, floor, self.shared.look.end) {
                    Some(before) => start = before,
                    None => break,
                }
            }
            while start < lines.start {
                let end = self.end_of(block, start);
                if self.sees_nul(block, start..end, nul) {
                    return STOP;
                }
                self.show(block, start..end, path, false)?;
                start = end;
            }
        }
        self.sees_nul(block, lines.clone(), nul);
        if self.state.quit || self.state.binary.is_some() && o.mode == Mode::Standard {
            if o.after > 0 {
                self.separate(self.state.base + lines.start as u64);
            }
            let end = self.state.base + lines.end as u64;
            let end = self.state.binary.map_or(end, |at| end.min(at));
            self.state.stopped.get_or_insert(end);
            return STOP;
        }
        self.show(block, lines, path, true)?;
        self.state.after = o.after;
        if self.writer.broken {
            return STOP;
        }
        if o.most == Some(self.state.lines) {
            self.state.full = true;
            if o.after == 0 || o.passthru {
                return STOP;
            }
        }
        GO
    }

    /// LINES have no match, or with -v one.
    fn missed(&mut self, block: &[u8], lines: Range<usize>, path: &[u8], nul: Nul) -> Flow {
        let o = self.o();
        // With -v this is of no use without --passthru.
        let stops = o.stop && self.state.lines > 0 && (!o.invert || o.passthru);
        let binary = self.state.binary.is_some() && o.mode == Mode::Standard;
        if binary && self.state.after > 0 && !o.quiet {
            // There is no more to be shown, and a match was.
            return STOP;
        }
        let shows = shows_lines(o.mode) && !o.quiet && !binary;
        if (o.passthru || self.state.after > 0) && shows {
            let mut start = lines.start;
            while start < lines.end && (o.passthru || self.state.after > 0) {
                let end = self.end_of(block, start);
                if self.sees_nul(block, start..end, nul) {
                    return STOP;
                }
                self.show(block, start..end, path, false)?;
                self.state.after = self.state.after.saturating_sub(1);
                start = end;
                if stops {
                    return STOP;
                }
            }
            if self.state.full && self.state.after == 0 {
                return STOP;
            }
        }
        match stops {
            true => STOP,
            false => GO,
        }
    }

    /// Say what is to be said of a file at its end.
    fn end(&mut self, path: &[u8], nul: Nul) {
        let o = self.o();
        let state = &self.state;
        let look = &self.shared.look;
        let quit = nul == Nul::Quit && state.quit;
        // What was counted before a NUL is not told, and so it is no match.
        let told = !quit || matches!(o.mode, Mode::Standard | Mode::Json | Mode::With) || o.quiet;
        if state.lines > 0 && told {
            self.state.told = true;
        }
        let state = &self.state;
        if o.quiet {
            return;
        }
        let writer = &mut self.writer;
        match o.mode {
            Mode::Standard => {
                let Some(at) = state.binary.filter(|_| state.lines > 0) else {
                    return;
                };
                if quit {
                    if state.began {
                        if self.shared.look.path {
                            look.put_path(&mut writer.text, path);
                            writer.text.extend_from_slice(b": ");
                        }
                        let text = format!(
                            "WARNING: stopped searching binary file after match (found \"\\0\" \
                             byte around offset {at})\n"
                        );
                        writer.text.extend_from_slice(text.as_bytes());
                    }
                    return;
                }
                if !state.began && !self.shared.alone {
                    writer.begin();
                }
                if look.path {
                    look.put_path(&mut writer.text, path);
                    writer.text.extend_from_slice(b": ");
                }
                let text = format!("binary file matches (found \"\\0\" byte around offset {at})\n");
                writer.text.extend_from_slice(text.as_bytes());
            }
            Mode::Count | Mode::CountMatches => {
                let count = match o.mode {
                    Mode::CountMatches => state.hits,
                    _ if self.shared.multiline && !o.invert => state.hits,
                    _ => state.lines,
                };
                if quit || state.lines == 0 && !o.zero {
                    return;
                }
                if look.path {
                    look.put_path(&mut writer.text, path);
                    writer.text.extend_from_slice(match o.null {
                        true => b"\0",
                        false => b":",
                    });
                }
                writer.text.extend_from_slice(count.to_string().as_bytes());
                look.finish(&mut writer.text, false);
            }
            Mode::With | Mode::Without => {
                if (state.lines > 0) == (o.mode == Mode::With) {
                    if !quit || o.mode == Mode::With {
                        look.title(&mut writer.text, path);
                    }
                    self.shared.without.store(true, Ordering::Relaxed);
                }
            }
            Mode::Json => {}
        }
    }
}

impl State {
    /// Whether the end of the line at END was put there.
    fn cut(&self, end: usize) -> bool {
        self.capped == Some(end)
    }
}

/// Read once, whatever signals come.
fn read(reader: &mut impl Read, buffer: &mut [u8]) -> io::Result<usize> {
    loop {
        match reader.read(buffer) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            result => return result,
        }
    }
}

impl Visit for Worker<'_> {
    fn found(&mut self, found: &Found) -> Next {
        if self.writer.broken {
            return Next::Stop;
        }
        match found.kind {
            Kind::Folder => return Next::Go,
            Kind::File => {}
            _ if found.depth == 0 => {}
            _ => return Next::Go,
        }
        let o = self.o();
        let input = found.is_input();
        if o.files {
            if let Some(most) = o.size.filter(|_| found.depth > 0) {
                let large = |file: File| file.metadata().is_ok_and(|data| data.len() > most);
                if found.open().is_ok_and(large) {
                    return Next::Go;
                }
            }
            self.shared.matched.store(true, Ordering::Relaxed);
            if o.quiet {
                return Next::Stop;
            }
            let path = if input { b"<stdin>" } else { found.path };
            self.shared.look.put_path(&mut self.writer.text, path);
            self.writer.text.push(if o.null { 0 } else { b'\n' });
            self.writer.line();
            self.writer.release();
            return Next::Go;
        }
        if input {
            // All lines that come are for the first who asks, however often the user named them.
            let _alone = self.shared.input.lock();
            let file = bu_sys::stdin_file().map_err(|error| error.to_string());
            if let Err(message) = file.and_then(|file| self.input(file, None, true)) {
                self.fail(&message);
            }
        } else {
            self.file(found);
        }
        self.writer.release();
        match o.quiet && !self.shared.counts && self.shared.matched.load(Ordering::Relaxed) {
            true => Next::Stop,
            false => Next::Go,
        }
    }

    fn trouble(&mut self, path: &[u8], trouble: Trouble) {
        self.shared.trouble(path, trouble);
    }

    fn idle(&mut self) {
        self.writer.finish();
    }
}

/// Whether the lines look other for the matches in them.
pub fn uses_parts(look: &Look) -> bool {
    let o = look.o;
    let parts = look.paint.is_some() || look.column || o.vimgrep || o.only || o.replace.is_some() || o.stats;
    shows_lines(o.mode) && !o.quiet && parts
}

/// Whether the matches are counted.
pub fn counts_hits(o: &Options) -> bool {
    o.mode == Mode::CountMatches || o.mode == Mode::Json || o.stats
}
