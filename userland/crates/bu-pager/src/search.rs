//! less(1) /pattern, ?pattern and --search-options. Keep match offsets
//! relative to the original byte stream, including invalid UTF-8.
use super::{
    filter,
    glyph::Ruler,
    keys::Ahead,
    layout::{Layout, Page, Position},
    plain::{Plain, Seen},
    Display, InputFile, Opened, Options, Source,
};
use crate::{options::Amount, Repeat};
use bu_bytes::ByteSlice;
use bu_regex::Regex;
use bu_screen::{Input, Key};
use std::{cell::Cell, io, ops::Range, time::Duration};

/// The input interval for / and ? differs from that for n and N.
pub struct View<'a, 'd> {
    pub index: usize,
    pub top: Position,
    pub page: &'a Page,
    pub layout: &'a Layout<'a, 'a>,
    pub display: &'a mut Display,
    pub ahead: &'a mut Ahead<'d>,
    /// What came in place of the end of the search. The key loop has it next.
    pub stop: &'a mut Option<Input>,
}
/// How much text the original wants behind a match before it goes there, if all matches stand out.
const LIT: usize = 7 << 10;

/// How far a search has come, as places in the text.
#[derive(Clone, Copy, Debug)]
pub struct Hunt {
    /// Behind the last line that was looked at.
    pub at: usize,
    /// Where it began, for one that goes around the end.
    from: usize,
    /// How many matches are still to come.
    left: usize,
}
impl Hunt {
    pub fn new(at: usize, count: usize) -> Self {
        Self {
            at,
            from: at,
            left: count,
        }
    }
}

pub struct Search {
    re: Regex,
    plain: Plain,
    /// What was typed, to read it again when the options change.
    pattern: Vec<u8>,
    flags: Vec<u8>,
    pub backwards: bool,
    pub hit: Option<usize>,
    /// ESC-u: the matches are not shown.
    pub hidden: bool,
    /// ESC-U: they do not come back before the next search.
    pub cleared: bool,
    pub begin: bool,
    pub across: bool,
    pub keep: bool,
    pub wrap: bool,
    /// Whether the last search went on at the other end of the text.
    pub wrapped: Cell<bool>,
    pub invert: bool,
    /// ^R: the pattern is plain text.
    as_text: bool,
    /// A command without a pattern could not use this one, so `n` cannot either.
    pub refused: bool,
    /// It is the pattern of a filter, whose matches are never shown.
    pub of_filter: bool,
    groups: Vec<usize>,
}

/// A line with what a search knows of its looks, so that they are worked out once
/// for all the matches in it.
pub struct Line<'a> {
    search: &'a Search,
    text: &'a [u8],
    seen: Option<Seen>,
}
impl Line<'_> {
    /// Where the search for the next match goes on.
    pub fn after(&self, text: &[u8], found: &Range<usize>) -> usize {
        self.search.re.after(text, found).min(text.len())
    }

    /// Where the pattern matches what the line looks like, as a part of the line.
    pub fn range(&self, from: usize) -> io::Result<Option<Range<usize>>> {
        let Some(seen) = &self.seen else {
            return self.search.found(self.text, from);
        };
        let from = seen.starts.partition_point(|&at| at < from);
        Ok(self.search.found(&seen.text, from)?.map(|span| {
            let start = seen.starts[span.start];
            let end = if span.is_empty() {
                start
            } else {
                seen.ends[span.end - 1]
            };
            start..end
        }))
    }
}

/// What stands before a pattern that is typed: the switches in a fixed order,
/// and `mark`.
pub fn edit_label(mark: &str, flags: &[u8]) -> Vec<u8> {
    const NAMES: [(u8, &str); 12] = [
        (b'N', "Non-match "),
        (b'F', "First-file "),
        (b'E', "EOF-ignore "),
        (b'K', "Keep-pos "),
        (b'R', "Regex-off "),
        (b'W', "Wrap "),
        (b'1', "Sub-1 "),
        (b'2', "Sub-2 "),
        (b'3', "Sub-3 "),
        (b'4', "Sub-4 "),
        (b'5', "Sub-5 "),
        (LITERAL, "Lit "),
    ];
    let on = NAMES.iter().filter(|(flag, _)| flags.contains(flag));
    let names: String = on.map(|&(_, name)| name).collect();
    (names + mark).into_bytes()
}

/// ^L: nothing at the start of the pattern is a switch.
pub const LITERAL: u8 = b'L';

/// The switch that a key at the start of a pattern stands for.
pub fn switch(key: u8) -> Option<u8> {
    Some(match key {
        b'!' => b'N',
        b'*' => b'E',
        b'@' => b'F',
        5 | 6 | 11 | 12 | 14 | 18 | 23 => key + 64,
        _ => return None,
    })
}

/// Turn a switch on, or off if it is on.
pub fn toggle(flags: &mut Vec<u8>, flag: u8) {
    if flags.contains(&flag) {
        flags.retain(|&f| f != flag);
        return;
    }
    // A search goes around the end or on into the next file.
    match flag {
        b'E' => flags.retain(|&f| f != b'W'),
        b'W' => flags.retain(|&f| f != b'E'),
        _ => (),
    }
    flags.push(flag);
}

impl Search {
    pub fn new(
        mut pattern: &[u8],
        backwards: bool,
        opt: &Options,
        modifiers: &[u8],
    ) -> io::Result<Self> {
        let mut flags = modifiers.to_vec();
        while let Some((&c, rest)) = pattern.split_first() {
            let Some(flag) = switch(c).filter(|_| !flags.contains(&LITERAL)) else {
                break;
            };
            flags.push(flag);
            pattern = rest;
        }
        let typed = pattern.to_vec();
        let icase = opt.ignore
            || opt.smart
                && !pattern
                    .units()
                    .any(|u| u.scalar().is_some_and(char::is_uppercase));
        let mut quoted = Vec::new();
        if flags.contains(&b'R') {
            for &b in pattern {
                if b"\\.^$[]{}*+?|()".contains(&b) {
                    quoted.push(b'\\')
                }
                quoted.push(b)
            }
        }
        // There is nothing before it to repeat.
        if !flags.contains(&b'R') && pattern.first().is_some_and(|c| b"*+?{".contains(c)) {
            return Err(io::Error::other("Invalid pattern"));
        }
        let pattern = if flags.contains(&b'R') {
            quoted.as_slice()
        } else {
            pattern
        };
        let re = Regex::new_bytes(
            pattern,
            bu_regex::Options {
                icase,
                extended: true,
                ..Default::default()
            },
        )
        .map_err(io::Error::other)?;
        Ok(Self {
            re,
            plain: Plain::new(opt),
            pattern: typed,
            as_text: flags.contains(&b'R'),
            refused: false,
            of_filter: false,
            backwards,
            hit: None,
            wrapped: Cell::new(false),
            hidden: false,
            cleared: false,
            begin: flags.contains(&b'F'),
            across: flags.contains(&b'E'),
            keep: flags.contains(&b'K'),
            wrap: flags.contains(&b'W'),
            invert: flags.contains(&b'N'),
            groups: flags
                .iter()
                .filter(|b| b.is_ascii_digit())
                .map(|&b| (b - b'0') as usize)
                .collect(),
            flags,
        })
    }

    /// The same search under options that changed, such as -i.
    pub fn renew(self, opt: &Options) -> io::Result<Self> {
        let flags = [self.flags.as_slice(), &[LITERAL]].concat();
        let mut query = Self::new(&self.pattern, self.backwards, opt, &flags)?;
        query.hit = self.hit;
        query.hidden = self.hidden;
        query.cleared = self.cleared;
        query.refused = self.refused;
        query.of_filter = self.of_filter;
        Ok(query)
    }

    /// The same pattern with the switches and the direction of a new command. There
    /// is none if ^R was there for just one of the two: they read it differently.
    pub fn again(&self, backwards: bool, opt: &Options, flags: &[u8]) -> Option<Self> {
        if self.as_text != flags.contains(&b'R') {
            return None;
        }
        let flags = [flags, &[LITERAL]].concat();
        let mut query = Self::new(&self.pattern, backwards, opt, &flags).ok()?;
        query.of_filter = self.of_filter;
        Some(query)
    }

    // Initial searches and prompted searches use the same horizontal target.
    pub fn visible_shift(
        &self,
        src: &mut Source,
        pos: usize,
        ruler: Ruler<'_>,
        width: usize,
        shift: usize,
    ) -> io::Result<usize> {
        let opt = ruler.opt;
        if !opt.chops() || opt.one_match || self.keep || self.invert {
            return Ok(shift);
        }
        let end = src.next(pos, false)?;
        let text = src.text(pos, end)?;
        let from = if opt.skip_columns {
            column_end(&text, opt.columns)
        } else {
            0
        };
        let Some(span) = self.range(&text, from)? else {
            return Ok(shift);
        };
        Ok(shift_for(&text, span, ruler, width, shift))
    }
}

/// How far to shift a line that is cut, so that a part of it is on the screen.
pub fn shift_for(
    text: &[u8],
    span: Range<usize>,
    ruler: Ruler<'_>,
    width: usize,
    shift: usize,
) -> usize {
    let opt = ruler.opt;
    let col = ruler.columns(text, span.start);
    let last = ruler.columns(text, span.end);
    let gutter = if opt.number {
        opt.number_width.min(width) + 1
    } else {
        0
    } + if opt.status {
        opt.status_width.min(width)
    } else {
        0
    };
    // The last column belongs to the mark of a chopped line.
    let room = width.saturating_sub(gutter + 1);
    if col < opt.columns || last < room {
        // The start of the line shows it.
        0
    } else if col < shift.saturating_add(opt.columns) || last >= shift.saturating_add(room) {
        let ahead = match opt.match_shift {
            Amount::Default => width / 2,
            amount => amount.size(width, 0),
        };
        let line = text.strip_suffix(b"\n").unwrap_or(text);
        // The end of the line, where that shows the match.
        let end = ruler.columns(line, line.len()).saturating_sub(room);
        if col >= end {
            end
        } else {
            col.saturating_sub(ahead)
        }
    } else {
        shift
    }
}

impl Search {
    pub fn on<'a>(&'a self, text: &'a [u8]) -> Line<'a> {
        Line {
            search: self,
            text,
            seen: self.plain.of(text),
        }
    }

    /// Where the pattern matches what a line looks like, as a part of the line.
    pub fn range(&self, text: &[u8], from: usize) -> io::Result<Option<Range<usize>>> {
        self.on(text).range(from)
    }

    /// Whether the pattern matches in the first rows of a longer line, where the end of
    /// the last row is not the end of the line for `$`.
    fn in_first_rows(&self, rows: &[u8], line: &[u8]) -> io::Result<bool> {
        let seen = self.plain.of(rows);
        let text = seen.as_ref().map_or(rows, |seen| &seen.text);
        match std::str::from_utf8(text) {
            Ok(text) if self.groups.is_empty() => {
                let found = self.re.find_in_chunk(text, 0, (true, false));
                Ok(found.map_err(io::Error::other)?.is_some())
            }
            // Such a match is there only as long as the rows below are not.
            _ if self.range(rows, 0)?.is_none() => Ok(false),
            _ => Ok(self
                .range(line, 0)?
                .is_some_and(|found| found.start < rows.len())),
        }
    }

    fn found(&self, text: &[u8], from: usize) -> io::Result<Option<Range<usize>>> {
        if self.groups.is_empty() {
            return self.re.find_at_bytes(text, from).map_err(io::Error::other);
        }
        let mut start = from;
        while start <= text.len() {
            let Some(mut caps) = self
                .re
                .captures_at_bytes(text, start)
                .map_err(io::Error::other)?
            else {
                break;
            };
            let Some(span) = caps[0].take() else { break };
            if self.groups.iter().all(|&i| {
                caps.get(i)
                    .is_some_and(|r| r.as_ref().is_some_and(|r| !r.is_empty()))
            }) {
                return Ok(Some(span));
            }
            start = self.re.after(text, &span);
        }
        Ok(None)
    }

    /// Where a search from the keyboard begins, and a match in the part of a long line that comes
    /// before that.
    fn start(
        &self,
        src: &mut Source,
        view: &View<'_, '_>,
        new_search: bool,
        backwards: bool,
    ) -> io::Result<(usize, Option<usize>)> {
        let &View {
            top, page, layout, ..
        } = view;
        let opt = layout.opt;
        if self.begin && new_search {
            return Ok((if backwards { src.len } else { 0 }, None));
        }
        // A search backwards from the bottom starts in the part of a long last
        // line that is on the screen.
        let edge = if page.next.row == 0 || backwards {
            page.next.byte
        } else {
            src.next(page.next.byte, false)?
        };
        let row = opt.target(layout.height + layout.header_rows);
        let target = page.offsets.get(row).copied().unwrap_or(top.byte);
        // Where the search starts in the middle of a long line.
        let mut rest = None;
        let at = if opt.skip_screen {
            if backwards {
                layout.covered(src, top)?.byte
            } else {
                rest = Some(page.next);
                edge
            }
        } else if new_search && !opt.skip_target {
            if backwards {
                edge
            } else if opt.header > 0 && !opt.skip_lines {
                // The lines that the header covers come first.
                layout.covered(src, top)?.byte
            } else if top.row > 0 {
                rest = Some(top);
                src.next(top.byte, false)?
            } else {
                top.byte
            }
        } else if backwards || row < page.lead {
            target
        } else {
            src.next(target, false)?
        };
        if let Some(place) = rest.filter(|place| place.row > 0) {
            let start = layout.start(src, place)?;
            let end = src.next(place.byte, false)?;
            let text = src.text(start, end)?;
            if self.range(&text, 0)?.is_some() != self.invert {
                return Ok((at, Some(start)));
            }
        }
        // The part of a line whose first rows are above the place to start at.
        if backwards && at < src.len {
            let place = if at == page.next.byte {
                page.next
            } else if at == top.byte {
                top
            } else {
                Position::at(at)
            };
            if place.row > 0 {
                let start = layout.start(src, place)?;
                let rows = src.text(at, start)?;
                let end = src.next(at, false)?;
                let line = src.text(at, end)?;
                if self.in_first_rows(&rows, &line)? != self.invert {
                    return Ok((at, Some(at)));
                }
            }
        }
        Ok((at, None))
    }

    /// Search from the screen. What ended a wait before there was a match is in `view.stop`.
    pub fn navigate(
        &self,
        src: &mut Source,
        view: View<'_, '_>,
        new_search: bool,
        repeat: Repeat,
    ) -> io::Result<Option<(usize, usize)>> {
        let index = view.index;
        let opt = view.layout.opt;
        let reverse = repeat.reverse;
        let backwards = self.backwards ^ reverse;
        let mut file = index;
        let (at, near) = self.start(src, &view, new_search, backwards)?;
        let mut hunt = match backwards || src.eof {
            true => Hunt::new(at, repeat.count),
            false => self.onward(src, at, repeat.count, view.display, opt)?,
        };
        if let Some(pos) = near {
            hunt.left -= 1;
            if hunt.left == 0 {
                return Ok(Some((index, pos)));
            }
        }
        if self.begin && new_search {
            file = if backwards { opt.files.len() - 1 } else { 0 };
        }
        let View {
            display,
            ahead,
            stop,
            ..
        } = view;

        loop {
            if file == index {
                let found = self.look(src, &mut hunt, reverse, display, ahead, opt, stop)?;
                if found.is_some() || stop.is_some() {
                    return Ok(found.map(|pos| (file, pos)));
                }
            } else if opt.files[file] != "-" {
                let name = &opt.files[file];
                match super::opened(InputFile::examine(name, opt), opt, display, ahead.decoder)? {
                    Opened::File(input) => {
                        let mut other = Source::new(input, opt)?;
                        let start = if backwards { other.len } else { 0 };
                        let mut there = Hunt::new(start, hunt.left);
                        let found =
                            self.find(&mut other, &mut there, reverse, self.wrap, display, opt)?;
                        if let Some(pos) = found {
                            return Ok(Some((file, pos)));
                        }
                        hunt.left = there.left;
                    }
                    Opened::Trouble(e) => {
                        display
                            .say(&super::say(super::open_trouble(name, &e)).unwrap_or_default())?;
                        match ahead.decoder.read(&mut display.tty, Duration::MAX)? {
                            Input::Key(Key::Enter) => (),
                            input => {
                                *stop = Some(input);
                                break;
                            }
                        }
                    }
                    Opened::Left(input) => {
                        *stop = Some(input);
                        break;
                    }
                }
            }
            if !self.across || self.wrap {
                break;
            }
            if backwards && file > 0 {
                file -= 1
            } else if !backwards && file + 1 < opt.files.len() {
                file += 1
            } else {
                break;
            }
        }

        Ok(None)
    }

    /// The match that `find` leads to, once a running pipe has sent what is needed to show it. A
    /// wait that is ended before that leaves no match, and what ended it in `stop`.
    #[allow(clippy::too_many_arguments)]
    pub fn look(
        &self,
        src: &mut Source,
        hunt: &mut Hunt,
        reverse: bool,
        display: &mut Display,
        ahead: &mut Ahead,
        opt: &Options,
        stop: &mut Option<Input>,
    ) -> io::Result<Option<usize>> {
        let backwards = self.backwards ^ reverse;
        let mut found = None;
        let behind = match opt.no_highlight || opt.one_match {
            true => 0,
            false => LIT,
        };
        *stop = super::wait_for(src, opt, display, ahead, |src, display| {
            if found.is_none() {
                // The end that ^W goes around is there when the pipe has ended.
                let wrap = self.wrap && backwards;
                found = self.find(src, hunt, reverse, wrap, display, opt)?;
            }
            Ok(found.map_or(backwards, |at| at + behind <= src.len))
        })?;
        if found.is_none() && stop.is_none() && src.eof {
            found = self.find(src, hunt, reverse, self.wrap, display, opt)?;
        }
        Ok(found.filter(|_| stop.is_none()))
    }

    /// A search forward from `at`, in a text that grows. Behind the last line it starts with that
    /// line if it has no end and no match yet, as what comes next belongs to it. A line that was
    /// found is behind the search, whatever becomes of it.
    pub fn onward(
        &self,
        src: &mut Source,
        at: usize,
        count: usize,
        display: &Display,
        opt: &Options,
    ) -> io::Result<Hunt> {
        if at >= src.len && src.len > 0 && !src.finished_line()? {
            let mut last = Hunt::new(src.prev(src.len, false)?, 1);
            if self.hit == Some(last.at) {
                return Ok(Hunt::new(at, count));
            }
            let found = self.find(src, &mut last, self.backwards, false, display, opt)?;
            if found.is_none() {
                return Ok(Hunt::new(last.at, count));
            }
        }
        Ok(Hunt::new(at, count))
    }

    /// The line with the last match that `hunt` asks for. With `wrap`, the search goes on at the
    /// other end of the text, up to where it began.
    pub fn find(
        &self,
        src: &mut Source,
        hunt: &mut Hunt,
        reverse: bool,
        wrap: bool,
        display: &Display,
        opt: &Options,
    ) -> io::Result<Option<usize>> {
        let backwards = self.backwards ^ reverse;
        let mut wrapped = false;
        self.wrapped.set(false);
        let floor = if opt.skip_lines {
            src.line(0, opt.header_start.saturating_add(opt.header))?
        } else {
            0
        };
        let mut at = hunt.at;
        if !backwards {
            // The rest of a line that has grown since it was looked at is no line of its own.
            at = src.line_from(at)?.max(floor);
            hunt.at = at;
        }
        while !display.tty.stopping() {
            // Lines that a filter hides are not there for a search.
            at = if backwards {
                filter::backward(opt, src, at, floor)?
            } else {
                filter::forward(opt, src, at)?
            };
            if if backwards {
                at <= floor
            } else {
                at >= src.len
            } {
                if !wrap || wrapped {
                    break;
                }
                wrapped = true;
                self.wrapped.set(true);
                at = if backwards { src.len } else { floor };
                continue;
            }
            if wrapped
                && if backwards {
                    at <= hunt.from
                } else {
                    at >= hunt.from
                }
            {
                break;
            }
            let (start, end) = if backwards {
                (src.prev(at, false)?, at)
            } else {
                (at, src.next(at, false)?)
            };
            let text = src.text(start, end)?;
            let from = if opt.skip_columns {
                column_end(&text, opt.columns)
            } else {
                0
            };
            at = if backwards { start } else { end };
            if self.range(&text, from)?.is_some() != self.invert {
                hunt.at = at;
                hunt.left -= 1;
                if hunt.left == 0 {
                    return Ok(Some(start));
                }
            }
        }
        if !backwards {
            // The last line can still grow, if there is no match in it yet.
            hunt.at = hunt.at.max(src.prev(src.len, false)?);
        }
        Ok(None)
    }
}
pub fn column_end(s: &[u8], mut count: usize) -> usize {
    let mut end = 0;
    for u in s.units() {
        if count == 0 {
            break;
        }
        count = count.saturating_sub(
            u.scalar()
                .map_or(1, |c| bu_locale::wcwidth(c).max(0) as usize),
        );
        end += u.width();
    }
    end
}
