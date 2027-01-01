//! Single-file text patches. Parsing and placement finish in memory, so
//! a rejected or malformed hunk never leaves a partially written file.
use super::content;
use crate::lines::rows as split;
use std::{borrow::Cow, ops::Range};
use Trouble::{Address, End, Line, Lost, Mangled, Mark};

mod merge;
mod reject;
pub use merge::{merge, Merged, Outcome};
pub use reject::{rewrite, Style};

#[derive(Clone, Copy)]
pub struct PatchOptions {
    pub reverse: bool,
    pub fuzz: usize,
}
impl Default for PatchOptions {
    fn default() -> Self {
        Self {
            reverse: false,
            fuzz: 2,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PatchError {
    /// A line that no hunk can have, counted from zero.
    Malformed(usize, Trouble),
    /// There is no hunk.
    Empty,
    Rejected(usize),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trouble {
    Line,
    /// The blank line that stands for one after the end does not fit.
    Lost,
    /// The lines that are missing at the end were not all context.
    Mangled,
    Address,
    End,
    /// The line has to start with this.
    Mark(&'static str),
}
impl PatchError {
    /// What patch(1) says about `delta`, whose first line has the number `first`
    /// in the whole input.
    pub fn explain(&self, delta: &[u8], first: usize) -> Option<Vec<u8>> {
        let &PatchError::Malformed(at, trouble) = self else {
            return None;
        };
        let line = first + at;
        let text = delta.split_inclusive(|&c| c == b'\n').nth(at);
        let what = match trouble {
            Trouble::Line => format!("malformed patch at line {line}: "),
            Trouble::Lost => return Some(format!("malformed patch at line {line}:  \n").into()),
            Trouble::Mangled => {
                return Some(format!("context mangled in hunk at line {line}").into())
            }
            Trouble::Address => format!("missing line number at line {line}: "),
            Trouble::End => return Some(b"unexpected end of file in patch".to_vec()),
            Trouble::Mark(_) if text.is_none_or(|t| !t.ends_with(b"\n")) => {
                let last = line - 1;
                return Some(format!("unexpected end of file in patch at line {last}").into());
            }
            Trouble::Mark("---") => {
                return Some(format!("'---' expected at line {line} of patch").into())
            }
            Trouble::Mark(mark) => {
                let what = "followed by space or tab expected at line";
                return Some(format!("'{mark}' {what} {line} of patch").into());
            }
        };
        Some([what.as_bytes(), text.unwrap_or_default()].concat())
    }
}
#[derive(Debug)]
pub struct Placement {
    /// Zero-based start in the unmodified input.
    pub start: usize,
    pub offset: isize,
    pub fuzz: usize,
}
#[derive(Debug)]
pub struct Applied {
    pub bytes: Vec<u8>,
    pub hunks: Vec<Placement>,
}
type Result<T> = std::result::Result<T, PatchError>;

struct Side<'a> {
    range: Range<usize>,
    // Context rows are copied from the target even when fuzz drops them.
    rows: Vec<(bool, &'a [u8])>,
}
impl<'a> Side<'a> {
    fn new(range: Range<usize>) -> Self {
        Self {
            range,
            rows: Vec::new(),
        }
    }
    fn context(&self) -> impl DoubleEndedIterator<Item = &'a [u8]> + '_ {
        self.rows.iter().filter_map(|&(keep, s)| keep.then_some(s))
    }
}
struct Hunk<'a> {
    old: Side<'a>,
    new: Side<'a>,
    /// The rest of the heading, such as the function that holds the change.
    title: &'a [u8],
}

fn number(s: &[u8]) -> Option<usize> {
    if !s.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(s).ok()?.parse().ok()
}
fn pair(s: &[u8]) -> Option<(usize, Option<usize>)> {
    let mut parts = s.splitn(2, |&x| x == b',');
    let first = number(parts.next()?)?;
    match parts.next() {
        None => Some((first, None)),
        Some(s) => Some((first, Some(number(s)?))),
    }
}
fn span(s: &[u8]) -> Option<Range<usize>> {
    let (start, count) = pair(s)?;
    let len = count.unwrap_or(1);
    let first = start.checked_sub(usize::from(len != 0))?;
    Some(first..first.checked_add(len)?)
}
fn inclusive(s: &[u8], empty: bool) -> Option<Range<usize>> {
    let (start, end) = pair(s)?;
    if empty && end.is_none() {
        return Some(start..start);
    }
    let last = end.unwrap_or(start);
    (start != 0 && start <= last && !empty).then(|| start - 1..last)
}

/// The lines of a patch, and how many have been read.
struct Input<'a> {
    lines: Vec<&'a [u8]>,
    at: usize,
}
impl<'a> Input<'a> {
    fn new(delta: &'a [u8]) -> Self {
        let lines = split(delta);
        Self { lines, at: 0 }
    }
    fn peek(&self) -> Option<&'a [u8]> {
        self.lines.get(self.at).copied()
    }
    /// The next line, unless the input ends before the line does.
    fn next(&mut self) -> Option<&'a [u8]> {
        let line = self.peek().filter(|s| s.ends_with(b"\n"))?;
        self.at += 1;
        Some(line)
    }
    /// An error about the line read last.
    fn odd(&self, trouble: Trouble) -> PatchError {
        PatchError::Malformed(self.at.saturating_sub(1), trouble)
    }
    fn line(&mut self) -> Result<&'a [u8]> {
        self.next().ok_or(PatchError::Malformed(self.at, End))
    }
    /// A line that is no text, without its end. Only text lines have a carriage return
    /// that means something.
    fn take(&mut self) -> Result<&'a [u8]> {
        let line = content(self.line()?);
        Ok(line.strip_suffix(b"\r").unwrap_or(line))
    }
    /// Whether the line read last has no newline in the file. That can be said of the
    /// `last` line of a file only.
    fn bare(&mut self, last: bool) -> Result<bool> {
        if !self.peek().is_some_and(|s| s.starts_with(b"\\ ")) {
            return Ok(false);
        }
        self.at += 1;
        if last {
            Ok(true)
        } else {
            Err(self.odd(Line))
        }
    }
}
/// `line` as it is in the file, which has no newline after it when `bare` is set.
fn text(line: &[u8], bare: bool) -> &[u8] {
    if bare {
        content(line)
    } else {
        line
    }
}
/// Add a line, or some that follow each other. A line that ended its own file without a newline
/// gets one when there is text after it here.
fn put(out: &mut Vec<u8>, line: &[u8]) {
    if out.last().is_some_and(|&c| c != b'\n') && !line.is_empty() {
        out.push(b'\n');
    }
    out.extend(line);
}
fn unified<'a>(input: &mut Input<'a>) -> Result<Hunk<'a>> {
    let line = input.peek().unwrap_or_default();
    let heading = input.take()?;
    let mut fields = heading.split(|&b| b == b' ').skip(1);
    let mut field = |sign| {
        let range = fields.next().and_then(|s| s.strip_prefix(&[sign]));
        range.and_then(span).ok_or(input.odd(Address))
    };
    let mut old = Side::new(field(b'-')?);
    let mut new = Side::new(field(b'+')?);
    if fields.next() != Some(b"@@") {
        return Err(input.odd(Line));
    }
    let rest: usize = fields.map(|s| s.len() + 1).sum();
    let title = if rest == 0 {
        b""
    } else {
        &content(line)[heading.len() - rest..]
    };
    let left = |side: &Side| side.range.len().saturating_sub(side.rows.len());
    let full = |side: &Side| left(side) == 0;
    let mut lost = false;
    loop {
        if full(&old) && full(&new) {
            break;
        }
        // Mail can lose the blank lines at the end of a patch, or its last context.
        let row = match input.next() {
            Some(row) => row,
            None if !lost && left(&new) > 3 => return Err(input.odd(End)),
            None => {
                lost = true;
                b" \n"
            }
        };
        let wrong = input.odd(if lost { Lost } else { Line });
        let (tag, rest) = (row[0], &row[1..]);
        let mut add = |sides: &mut [&mut Side<'a>], kept, line| {
            if sides.iter().any(|s| full(s)) {
                return Err(wrong);
            }
            let last = |s: &Side| s.rows.len() + 1 == s.range.len();
            let line = text(line, input.bare(sides.iter().all(|s| last(s)))?);
            sides.iter_mut().for_each(|s| s.rows.push((kept, line)));
            Ok(())
        };
        match tag {
            b' ' => add(&mut [&mut old, &mut new], true, rest)?,
            // The blank at the start got lost.
            b'\n' | b'\t' => add(&mut [&mut old, &mut new], true, row)?,
            b'-' => add(&mut [&mut old], false, rest)?,
            b'+' => add(&mut [&mut new], false, rest)?,
            _ => return Err(wrong),
        }
    }
    // Every line that changes got lost.
    if lost && old.rows.iter().chain(&new.rows).all(|row| row.0) {
        return Err(input.odd(Lost));
    }
    Ok(Hunk { old, new, title })
}

/// The lines of one side of a normal hunk.
fn rows<'a>(input: &mut Input<'a>, side: &mut Side<'a>, mark: &'static str) -> Result<()> {
    for left in (1..=side.range.len()).rev() {
        let missing = PatchError::Malformed(input.at, Mark(mark));
        let rest = input.next().and_then(|s| s.strip_prefix(mark.as_bytes()));
        let line = match rest.ok_or(missing)? {
            // diff --suppress-blank-empty leaves the blank out.
            b"\n" => b"\n",
            [b' ' | b'\t', line @ ..] => line,
            _ => return Err(missing),
        };
        side.rows.push((false, text(line, input.bare(left == 1)?)));
    }
    Ok(())
}
fn normal<'a>(input: &mut Input<'a>) -> Result<Hunk<'a>> {
    let header = input.take()?;
    let at = header.iter().position(|b| b"acd".contains(b));
    let at = at.ok_or(input.odd(Line))?;
    let cmd = header[at];
    let side = |s, empty| inclusive(s, empty).map(Side::new).ok_or(input.odd(Line));
    let mut old = side(&header[..at], cmd == b'a')?;
    let mut new = side(&header[at + 1..], cmd == b'd')?;
    rows(input, &mut old, "<")?;
    if cmd == b'c' {
        let missing = PatchError::Malformed(input.at, Mark("---"));
        if !matches!(input.take(), Ok(b"---")) {
            return Err(missing);
        }
    }
    rows(input, &mut new, ">")?;
    Ok(Hunk {
        old,
        new,
        title: b"",
    })
}

fn context_side<'a>(input: &mut Input<'a>, old: bool) -> Result<Side<'a>> {
    let (head, tail, mark) = if old {
        (b"*** ", b" ****", b'-')
    } else {
        (b"--- ", b" ----", b'+')
    };
    let addr = input.take()?.strip_prefix(head);
    let addr = addr.and_then(|s| s.strip_suffix(tail));
    let range = addr.and_then(|s| inclusive(s, s == b"0"));
    let mut side = Side::new(range.ok_or(input.odd(Line))?);
    while let Some(row) = input.peek().filter(|_| side.rows.len() < side.range.len()) {
        // diff -T has a tab after a mark, and --suppress-blank-empty leaves out the blank
        // before an empty line.
        let (kept, line) = match row {
            [b'\n' | b'\t', ..] => (true, row),
            [b' ', b' ' | b'\t', line @ ..] => (true, line),
            [c, rest @ ..] if *c == b'!' || *c == mark => match rest {
                b"\n" => (false, rest),
                [b' ' | b'\t', line @ ..] => (false, line),
                _ => break,
            },
            _ => break,
        };
        if input.next().is_none() {
            break;
        }
        let last = side.rows.len() + 1 == side.range.len();
        side.rows.push((kept, text(line, input.bare(last)?)));
    }
    Ok(side)
}
fn context<'a>(input: &mut Input<'a>) -> Result<Hunk<'a>> {
    let heading = input.take()?;
    let begin = input.at;
    let mut old = context_side(input, true)?;
    let mut new = context_side(input, false)?;
    // The context at the end of the input can be lost. The old lines still have it.
    let lost = new.range.len().saturating_sub(new.rows.len());
    if lost > 0 && !new.rows.is_empty() && input.peek().is_none() && old.rows.len() >= lost {
        let rest = &old.rows[old.rows.len() - lost..];
        if !rest.iter().all(|r| r.0) {
            return Err(PatchError::Malformed(begin, Mangled));
        }
        new.rows.extend_from_slice(rest);
    }
    // Context format omits the unchanged half. A lone number can
    // denote an empty range just after that line (zero context).
    fill(&mut old, &new);
    fill(&mut new, &old);
    let title = heading.strip_prefix(b"***************").unwrap_or_default();
    Ok(Hunk { old, new, title })
}
fn fill<'a>(side: &mut Side<'a>, other: &Side<'a>) {
    if side.rows.is_empty() {
        side.rows.extend(other.context().map(|s| (true, s)));
        if side.rows.is_empty() && side.range.len() == 1 {
            side.range.start = side.range.end;
        }
    }
}

fn parse(delta: &[u8]) -> Result<Vec<Hunk<'_>>> {
    parse_lines(&mut Input::new(delta)).map(|(hunks, _)| hunks)
}
/// The number of bytes up to the end of the last hunk.
pub fn extent(delta: &[u8]) -> Result<usize> {
    let mut input = Input::new(delta);
    let (_, used) = parse_lines(&mut input)?;
    Ok(input.lines[..used].iter().map(|s| s.len()).sum())
}
/// Whether a line that starts with a digit is a command where a hunk can begin. After a hunk
/// of a unified or context diff, only one of an ed script is, which would change the text that
/// the hunks give, and which no hunk can have. Any other number there is prose.
fn commands(line: &[u8], first: bool, plain: bool) -> bool {
    let line = line.strip_suffix(b"\n").unwrap_or(line);
    let number = |b: &u8| b.is_ascii_digit() || *b == b',';
    if !plain {
        let digits = line.iter().take_while(|b| number(b)).count();
        return matches!(&line[digits..], [b'a' | b'c' | b'd' | b'i']);
    }
    line.iter().all(|b| number(b) || b"acd".contains(b))
        // A number above the first command is prose.
        && (!first || line.iter().any(u8::is_ascii_lowercase))
}
fn parse_lines<'a>(input: &mut Input<'a>) -> Result<(Vec<Hunk<'a>>, usize)> {
    let mut used = 0;
    let mut hunks = Vec::new();
    // Whether all hunks up to here are those of a normal diff.
    let mut plain = true;
    while let Some(s) = input.peek() {
        let h = if s.starts_with(b"@@ ") {
            plain = false;
            unified(input)?
        } else if s.starts_with(b"***************") {
            if input.at + 1 == input.lines.len() && hunks.is_empty() {
                return Err(PatchError::Empty);
            }
            plain = false;
            context(input)?
        } else if s[0].is_ascii_digit() && commands(s, hunks.is_empty(), plain) {
            normal(input)?
        } else {
            // Skip surrounding prose, but never swallow another file,
            // a broken hunk header or surplus patch rows as a trailer.
            input.at += 1;
            let trailer = matches!(s, b"-- \n" | b"--\n");
            if s.starts_with(b"@@")
                || !hunks.is_empty()
                    && !trailer
                    && (s.starts_with(b"diff ")
                        || s.starts_with(b"Index: ")
                        || b"+-*<>!\\".contains(&s[0]))
            {
                return Err(input.odd(Line));
            }
            continue;
        };
        if h.old.rows.len() != h.old.range.len()
            || h.new.rows.len() != h.new.range.len()
            || !h.old.context().eq(h.new.context())
            || h.old.rows.iter().chain(&h.new.rows).all(|r| r.0)
            || isize::try_from(h.old.range.end.max(h.new.range.end)).is_err()
        {
            let trouble = if input.peek().is_none() && h.new.rows.len() < h.new.range.len() {
                End
            } else {
                Line
            };
            return Err(input.odd(trouble));
        }
        hunks.push(h);
        used = input.at;
    }
    if hunks.is_empty() && input.at > 0 {
        return Err(PatchError::Empty);
    }
    Ok((hunks, used))
}

// Strip one transport CR only when headers and data use CRLF
// throughout. LF headers with CRLF data describe literal CR bytes.
fn transport(delta: &[u8]) -> Cow<'_, [u8]> {
    if !delta.ends_with(b"\r\n")
        || !delta
            .split_inclusive(|&c| c == b'\n')
            .all(|line| line.ends_with(b"\r\n"))
    {
        return Cow::Borrowed(delta);
    }
    let mut bytes = Vec::with_capacity(delta.len());
    for line in delta.split_inclusive(|&c| c == b'\n') {
        bytes.extend_from_slice(&line[..line.len() - 2]);
        bytes.push(b'\n');
    }
    Cow::Owned(bytes)
}

fn loose_match(mut a: &[u8], mut b: &[u8]) -> bool {
    let blank = |c: &u8| matches!(c, b' ' | b'\t');
    // Blanks at the end of a line match none.
    if let (Some(x), Some(y)) = (a.strip_suffix(b"\n"), b.strip_suffix(b"\n")) {
        (a, b) = (x, y);
    }
    let end = |s: &[u8]| s.iter().rposition(|c| !blank(c)).map_or(0, |at| at + 1);
    (a, b) = (&a[..end(a)], &b[..end(b)]);
    while let (Some(x), Some(y)) = (a.first(), b.first()) {
        if blank(x) && blank(y) {
            while a.first().is_some_and(blank) {
                a = &a[1..];
            }
            while b.first().is_some_and(blank) {
                b = &b[1..];
            }
        } else if x == y {
            a = &a[1..];
            b = &b[1..];
        } else {
            return false;
        }
    }
    a.is_empty() && b.is_empty()
}
fn locate(
    src: &[&[u8]],
    hunk: &Hunk,
    cursor: usize,
    offset: isize,
    max_fuzz: usize,
    same: &dyn Fn(&[u8], &[u8]) -> bool,
) -> Option<Placement> {
    let old = &hunk.old;
    let guess = old.range.start as i128 + offset as i128;
    // Lines without context that belong after the end of a shorter file go to its end.
    if old.rows.is_empty() && guess > src.len() as i128 {
        return Some(Placement {
            start: src.len(),
            offset,
            fuzz: 0,
        });
    }
    // An insertion has only context on the input side. Count the
    // common edges on both sides so fuzz never crosses the insertion.
    let prefix = old
        .rows
        .iter()
        .zip(&hunk.new.rows)
        .take_while(|(a, b)| a.0 && b.0)
        .count();
    let suffix = old
        .rows
        .iter()
        .rev()
        .zip(hunk.new.rows.iter().rev())
        .take_while(|(a, b)| a.0 && b.0)
        .count();
    let depth = prefix.max(suffix);
    for fuzz in 0..=max_fuzz.min(depth) {
        let keep = depth - fuzz;
        let skip = prefix.saturating_sub(keep);
        let end = old.rows.len() - suffix.saturating_sub(keep);
        let Some(last) = src.len().checked_sub(end).filter(|&n| n >= cursor) else {
            continue;
        };
        let center = guess.clamp(cursor as i128, last as i128) as usize;
        for step in 0..=(last - center).max(center - cursor) {
            let forward = center.checked_add(step);
            let backward = center.checked_sub(step).filter(|_| step != 0);
            for pos in [forward, backward].into_iter().flatten() {
                if pos < cursor || pos > last {
                    continue;
                }
                if old.rows.is_empty() && pos as i128 != guess {
                    continue;
                }
                if prefix < keep && old.range.start == 0 && pos != 0 {
                    continue;
                }
                if suffix < keep && pos != last {
                    continue;
                }
                if old.rows[skip..end]
                    .iter()
                    .map(|r| r.1)
                    .zip(&src[pos + skip..pos + end])
                    .all(|(a, b)| same(a, b))
                {
                    return Some(Placement {
                        start: pos,
                        offset: pos as isize - old.range.start as isize,
                        fuzz,
                    });
                }
            }
        }
    }
    None
}

/// Apply normal, unified or context text for one file. Rejection numbers
/// are one-based. Offsets refer to original input lines, before edits.
pub fn apply(source: &[u8], delta: &[u8], options: PatchOptions) -> Result<Applied> {
    let partial = apply_partial(source, &transport(delta), options, false)?;
    if let Some(&n) = partial.rejected.first() {
        return Err(PatchError::Rejected(n));
    }
    Ok(partial.applied)
}

pub struct Partial {
    pub applied: Applied,
    pub rejected: Vec<usize>,
    pub ranges: Vec<Range<usize>>,
    /// For each hunk, the net number of lines earlier hunks added.
    pub shifts: Vec<isize>,
    /// Rejected hunks whose first line ends in a carriage return where the
    /// file's line at the place tried does not, or the other way around.
    pub endings: Vec<usize>,
}
/// Preserve the original input at rejected hunks, returning one-based indices.
pub fn apply_partial(
    source: &[u8],
    delta: &[u8],
    options: PatchOptions,
    loose: bool,
) -> Result<Partial> {
    apply_defined(source, delta, options, loose, None)
}
/// Like apply_partial, but keep both texts of each change when `define` names
/// the preprocessor macro that chooses the new one.
pub fn apply_defined(
    source: &[u8],
    delta: &[u8],
    options: PatchOptions,
    loose: bool,
    define: Option<&[u8]>,
) -> Result<Partial> {
    let mut rejected = Vec::new();
    let mut ranges = Vec::new();
    let (mut shifts, mut endings) = (Vec::new(), Vec::new());
    let mut shift = 0;
    let src = split(source);
    let same = |a: &[u8], b: &[u8]| a == b || loose && loose_match(a, b);
    let mut result = Applied {
        bytes: Vec::with_capacity(source.len()),
        hunks: Vec::new(),
    };
    // Lines that stay are copied together.
    let place = |at: usize| match src.get(at) {
        Some(line) => line.as_ptr() as usize - source.as_ptr() as usize,
        None => source.len(),
    };
    let text = |lines: Range<usize>| &source[place(lines.start)..place(lines.end)];
    let mut cursor = 0;
    let mut offset = 0;
    for (i, mut h) in parse(delta)?.into_iter().enumerate() {
        if options.reverse {
            std::mem::swap(&mut h.old, &mut h.new);
        }
        ranges.push(h.old.range.clone());
        shifts.push(shift);
        let Some(p) = locate(&src, &h, cursor, offset, options.fuzz, &same) else {
            rejected.push(i + 1);
            // The place is the one the report names, or the last line.
            let at = h.old.range.start.saturating_add_signed(shift);
            let returns = |line: &[u8]| line.ends_with(b"\r\n");
            let line = src.get(at).or(src.last()).map(|line| returns(line));
            let first = h.old.rows.first().map(|row| returns(row.1));
            if line.zip(first).is_some_and(|(a, b)| a != b) {
                endings.push(i + 1);
            }
            continue;
        };
        shift += h.new.rows.len() as isize - h.old.rows.len() as isize;
        put(&mut result.bytes, text(cursor..p.start));
        // Only trailing context dropped by fuzz can extend beyond EOF.
        let missing = h.old.rows.len().saturating_sub(src.len() - p.start);
        h.old.rows.truncate(h.old.rows.len() - missing);
        h.new.rows.truncate(h.new.rows.len() - missing);
        // Leave shared trailing context in the source for the next
        // search. The cursor copies it exactly once, even at EOF.
        let trailing = h
            .old
            .rows
            .iter()
            .rev()
            .zip(h.new.rows.iter().rev())
            .take_while(|(a, b)| a.0 && b.0)
            .count();
        h.old.rows.truncate(h.old.rows.len() - trailing);
        h.new.rows.truncate(h.new.rows.len() - trailing);
        for group in reject::groups(&h.old.rows, &h.new.rows) {
            let (was, now) = match group {
                reject::Group::Kept(a, _) => {
                    put(&mut result.bytes, text(p.start + a.start..p.start + a.end));
                    continue;
                }
                reject::Group::Changed(a, b) => (a, &h.new.rows[b]),
            };
            let was = &src[p.start + was.start..p.start + was.end];
            let Some(name) = define else {
                now.iter().for_each(|r| put(&mut result.bytes, r.1));
                continue;
            };
            let word: &[u8] = if was.is_empty() {
                b"#ifdef "
            } else {
                b"#ifndef "
            };
            directive(&mut result.bytes, &[word, name]);
            was.iter().for_each(|s| put(&mut result.bytes, s));
            if !was.is_empty() && !now.is_empty() {
                directive(&mut result.bytes, &[b"#else"]);
            }
            now.iter().for_each(|r| put(&mut result.bytes, r.1));
            directive(&mut result.bytes, &[b"#endif"]);
        }
        cursor = p.start + h.old.rows.len();
        offset = p.offset;
        result.hunks.push(p);
    }
    put(&mut result.bytes, text(cursor..src.len()));
    Ok(Partial {
        applied: result,
        rejected,
        ranges,
        shifts,
        endings,
    })
}
/// Write a preprocessor line, which needs a line of its own.
fn directive(out: &mut Vec<u8>, words: &[&[u8]]) {
    if out.last().is_some_and(|&c| c != b'\n') {
        out.push(b'\n');
    }
    words.iter().for_each(|s| out.extend(*s));
    out.push(b'\n');
}

/// Interpret only the edit vocabulary of diff -e and diff3 -e. No external editor or shell.
/// Scripts lack deleted text and hence cannot be reversed. Other lines are text around the
/// script, such as the header of a mail, unless ed would change the text for them.
pub fn apply_ed<'a>(source: &'a [u8], script: &'a [u8]) -> Result<Vec<u8>> {
    let mut text = split(source);
    let mut input = Input::new(script);
    // The current line, counted from one.
    let mut current = 0_usize;
    let (mut found, mut known) = (false, true);
    while input.peek().is_some_and(|s| s.ends_with(b"\n")) {
        let cmd = input.take()?;
        let digits = |c: &u8| c.is_ascii_digit() || *c == b',';
        let (addr, op) = cmd.split_at(cmd.iter().take_while(|c| digits(c)).count());
        let shape = match op {
            [b'a' | b'c' | b'd' | b'i'] => found || !addr.is_empty(),
            b"s/.//" | b"s/^\\.//" => found || !addr.is_empty(),
            _ => false,
        };
        if !shape {
            if changes_text(cmd, found) {
                return Err(input.odd(Line));
            }
            known = false;
            continue;
        }
        if addr.is_empty() && !known {
            // The line that it is about is not known.
            return Err(input.odd(Line));
        }
        (found, known) = (true, true);
        let op = op[0];
        // Text can go before the first line, and after line 0.
        let range = match (addr, op) {
            (b"", b'a' | b'i') => Some(current..current),
            (b"", _) => current.checked_sub(1).map(|start| start..current),
            _ if op == b'a' => pair(addr).map(|(n, last)| last.unwrap_or(n)).map(|n| n..n),
            (b"0", b'i') => Some(0..0),
            _ => inclusive(addr, false),
        };
        let mut range = range.ok_or(input.odd(Line))?;
        if range.end > text.len() {
            return Err(input.odd(Line));
        }
        let asked = range.end;
        if op == b'i' {
            range.end = range.end.saturating_sub(1);
            range.start = range.end;
        }
        if op == b's' {
            let dots = cmd.ends_with(b"\\.//");
            let mut last = None;
            for (n, line) in text[range.clone()].iter_mut().enumerate() {
                let bare = content(line);
                if if dots {
                    bare.starts_with(b".")
                } else {
                    !bare.is_empty()
                } {
                    let first = std::str::from_utf8(bare).ok();
                    let first = first.and_then(|s| s.chars().next());
                    *line = line.split_at(first.map_or(1, char::len_utf8)).1;
                    last = Some(range.start + n + 1);
                }
            }
            // ed ends a script here too.
            current = last.ok_or(input.odd(Line))?;
            continue;
        }
        let mut rows = Vec::new();
        if op != b'd' {
            loop {
                let line = input.peek().ok_or(input.odd(End))?;
                input.at += 1;
                if line == b".\n" {
                    break;
                }
                rows.push(line);
            }
        }
        let after = range.start + rows.len();
        let none = rows.is_empty();
        text.splice(range, rows);
        current = match op {
            b'i' if none => asked,
            // A line that goes leaves the next one current.
            b'c' | b'd' if none => (after + 1).min(text.len()),
            _ => after,
        };
    }
    if !found {
        return Err(PatchError::Empty);
    }
    // An editor always ends the last line.
    let mut bytes = text.concat();
    if bytes.last().is_some_and(|&c| c != b'\n') {
        bytes.push(b'\n');
    }
    Ok(bytes)
}
/// Whether ed would change the text for a line that is none of the commands above. To pass
/// over it would give other text than the script is for. Once a script has been `found`, a
/// command without an address is about the current line.
fn changes_text(line: &[u8], found: bool) -> bool {
    // A line that a pattern or a number finds.
    let rest = match line {
        [mark @ (b'/' | b'?'), rest @ ..] => match rest.iter().position(|c| c == mark) {
            Some(end) => &rest[end + 1..],
            None => return false,
        },
        _ => line,
    };
    let part = |c: &u8| c.is_ascii_digit() || b".$,;+-%".contains(c);
    let (addr, op) = rest.split_at(rest.iter().take_while(|c| part(c)).count());
    let given = found || rest.len() < line.len() || addr.iter().any(|c| !b"+-;".contains(c));
    let Some((&letter, rest)) = op.split_first() else {
        return false;
    };
    // The delimiter stands at least twice.
    let twice = || {
        let mark = rest.first().filter(|c| c.is_ascii_punctuation());
        mark.is_some_and(|mark| rest[1..].contains(mark))
    };
    match letter {
        b's' if rest.is_empty() => given,
        b's' => twice(),
        b'g' | b'v' | b'G' | b'V' => rest.first() == Some(&b'/') && twice() || given && twice(),
        b'a' | b'c' | b'd' | b'i' | b'j' => given && rest.iter().all(|c| b"lnp".contains(c)),
        b'm' | b't' => given && rest.iter().all(part),
        b'r' => given && (rest.is_empty() || rest.starts_with(b" ")),
        // Another file takes the place of the text, or the last change is taken back.
        b'e' | b'E' => found && rest.starts_with(b" "),
        b'u' | b'x' => found && rest.is_empty(),
        _ => false,
    }
}
