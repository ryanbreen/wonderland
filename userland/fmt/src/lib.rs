//! Paragraph filling following the GNU coreutils manual, section 4.1.
#![forbid(unsafe_code)]

use bu_diag::Diagnostics;
use bu_opt::{Arg, Spec};
use std::ffi::{OsStr, OsString};
use std::io::{self, BufRead, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::process::ExitCode;

const HELP: &str = "\
Usage: fmt [OPTION]... [FILE]...
Fill paragraphs from files or standard input (-). Blank lines separate paragraphs.
  -w, --width=N             Set the line limit (normally 75). -N also works.
  -g, --goal=N              Aim for N columns, allowing room for longer lines.
  -p, --prefix=TEXT         Reflow only lines with TEXT after their indentation.
  -u, --uniform-spacing     Use one space between words and two between sentences.
  -s, --split-only          Keep every input line break.
  -c, --crown-margin        Use the second line's margin for continuation lines.
  -t, --tagged-paragraph    Start with a separate line if the first margins match.
      --help                Show usage
      --version             Show release
";
const OPTIONS: &[Spec] = &[
    Spec::new("width", Some('w'), Arg::Required),
    Spec::new("goal", Some('g'), Arg::Required),
    Spec::new("prefix", Some('p'), Arg::Required),
    Spec::new("uniform-spacing", Some('u'), Arg::Flag),
    Spec::new("split-only", Some('s'), Arg::Flag),
    Spec::new("crown-margin", Some('c'), Arg::Flag),
    Spec::new("tagged-paragraph", Some('t'), Arg::Flag),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];

#[derive(Default)]
struct Options<'a> {
    width: usize,
    goal: usize,
    /// The prefix without the spaces around it, how many are before it, and how many columns
    /// a line has at least from its start on.
    prefix: &'a [u8],
    lead: usize,
    room: usize,
    uniform: bool,
    split: bool,
    crown: bool,
    tagged: bool,
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let diag = Diagnostics("fmt");
    if let Err(e) = bu_sys::default_sigpipe() {
        return diag.error(e, 1);
    }
    let mut args: Vec<_> = argv.skip(1).collect();
    if let Some(first) = args.first_mut() {
        if first.as_bytes().first() == Some(&b'-')
            && first.as_bytes().get(1).is_some_and(u8::is_ascii_digit)
        {
            let mut arg = OsString::from("-w");
            arg.push(OsStr::from_bytes(&first.as_bytes()[1..]));
            *first = arg;
        }
    }
    let mut parsed = match bu_opt::getopt_native(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => return diag.usage_os(&e, 1),
    };
    let mut opts = Options::default();
    let (mut width, mut goal) = (None, None);
    for option in parsed.options {
        let value = option.value.unwrap_or_default();
        match option.name {
            "help" => return diag.help(HELP, 0),
            "version" => return diag.version(env!("CARGO_PKG_VERSION"), 0),
            "width" | "goal" => {
                let Some(n) = value.to_str().and_then(|s| s.parse::<u32>().ok()) else {
                    return diag.error(
                        format_args!("invalid width: {}", bu_quote::locale(value)),
                        1,
                    );
                };
                if option.name == "width" {
                    // The pinned coreutils oracle accepts widths through 2500.
                    if n > 2500 {
                        return diag.error(
                            format_args!(
                                "invalid width: {}: Numerical result out of range",
                                bu_quote::locale(value)
                            ),
                            1,
                        );
                    }
                    width = Some(n as usize);
                } else {
                    goal = Some(n as usize);
                }
            }
            "prefix" => {
                let spaces = |b: &&u8| **b == b' ';
                let value = value.as_bytes();
                opts.lead = value.iter().take_while(spaces).count();
                opts.prefix = &value[opts.lead..];
                opts.room = opts.prefix.len();
                let after = opts.prefix.iter().rev().take_while(spaces).count();
                opts.prefix = &opts.prefix[..opts.room - after];
            }
            "uniform-spacing" => opts.uniform = true,
            "split-only" => opts.split = true,
            "crown-margin" => opts.crown = true,
            "tagged-paragraph" => opts.tagged = true,
            _ => unreachable!(),
        }
    }
    // As in the original, -s goes before -c, and -c before -t.
    opts.crown &= !opts.split;
    opts.tagged &= !(opts.split || opts.crown);
    opts.width = width.unwrap_or_else(|| goal.map_or(75, |g| g + 10));
    // The manual's "7% shorter" goal. Ties against the reference at widths
    // 20 to 100 place it at 93.5% of the width, rounded down.
    opts.goal = goal.unwrap_or(opts.width * 187 / 200);
    if opts.goal > width.unwrap_or(75) {
        return diag.error(
            format_args!(
                "invalid width: {}: Value too large for defined data type",
                bu_quote::locale(opts.goal.to_string())
            ),
            1,
        );
    }
    if parsed.operands.is_empty() {
        parsed.operands.push(OsStr::new("-"));
    }
    let mut failed = false;
    let result = bu_diag::stdout(|out| {
        for path in parsed.operands {
            let input = match bu_io::input(path) {
                Ok(input) => input,
                Err(e) => {
                    failed = true;
                    diag.error(
                        format_args!(
                            "cannot open {} for reading: {}",
                            bu_quote::diagnostic(path),
                            bu_diag::file_error(&e)
                        ),
                        1,
                    );
                    continue;
                }
            };
            let result = opts.fill(input, out);
            if result.as_ref().is_err_and(bu_diag::is_write_error) {
                return result;
            }
            if result.is_err() {
                failed = true;
                diag.error("read error", 1);
            }
        }
        Ok(())
    });
    diag.finish(result, u8::from(failed))
}

fn blank(b: &u8) -> bool {
    matches!(b, b' ' | b'\t')
}

fn ends_word(b: &u8) -> bool {
    matches!(b, b' ' | b'\t'..=b'\r')
}

fn column(mut col: usize, bytes: &[u8]) -> usize {
    for &b in bytes {
        col += if b == b'\t' { 8 - col % 8 } else { 1 };
    }
    col
}

/// Hand over the leading bytes that match, as they arrive. Stop before the
/// first byte that does not match, or at the end of input.
fn take_while(
    input: &mut impl BufRead,
    matches: impl Fn(&u8) -> bool,
    mut take: impl FnMut(&[u8]),
) -> io::Result<()> {
    loop {
        let bytes = input.fill_buf()?;
        let n = bytes.iter().position(|b| !matches(b));
        let found = n.is_some() || bytes.is_empty();
        let n = n.unwrap_or(bytes.len());
        take(&bytes[..n]);
        input.consume(n);
        if found {
            return Ok(());
        }
    }
}
fn line_end(input: &mut impl BufRead) -> io::Result<bool> {
    Ok(matches!(input.fill_buf()?.first(), None | Some(b'\n')))
}
/// Step past the end of a line, which the last line can lack.
fn next_line(input: &mut impl BufRead) -> io::Result<()> {
    let n = input.fill_buf()?.len().min(1);
    input.consume(n);
    Ok(())
}

/// The most words, and the most bytes in them, whose lines are chosen together. A longer
/// paragraph is printed in parts. Measured: with one word or byte more, the reference prints
/// some of the lines that it has, and goes on from there.
const WORDS: usize = 998;
const BYTES: usize = 5000;

/// The most indentation to keep while looking for a prefix. A line without
/// the prefix is copied byte for byte, so its blanks have to wait for the
/// answer.
const INDENT: usize = 8 * 1024 * 1024;

struct Word {
    len: usize,
    gap: usize,
    /// Starts with a bracket or a quote.
    opens: bool,
    final_word: bool,
    /// Ends in a period, question mark or exclamation mark that does not end
    /// a sentence, so a break after it would make one.
    abbreviation: bool,
    /// Ends in other ASCII punctuation.
    punctuation: bool,
}

/// The best line that starts at a word.
#[derive(Clone, Copy, Default)]
struct Line {
    /// The cost of it and all lines after it.
    cost: i64,
    /// The cost of the line itself, without the break after it.
    own: i64,
    /// The word that starts the next line.
    next: usize,
    length: usize,
    /// The cost of a break before the word.
    before: i64,
}

#[derive(Default)]
struct Paragraph {
    /// The text of the words, and after it that of a word that is being read.
    text: Vec<u8>,
    words: Vec<Word>,
    /// Bytes of text in words.
    size: usize,
    /// The best line from each word on, and one that stands for the end.
    best: Vec<Line>,
    /// The length of the last line already printed.
    previous: Option<usize>,
    /// Whether the start of a line is written already, with the start of a long word.
    started: bool,
    /// Whether the last word already printed ended a sentence.
    printed: Option<bool>,
    /// Whether a part of the paragraph was printed.
    again: bool,
    first: usize,
    rest: usize,
    leading: usize,
    lines: usize,
    /// Whether this file has shown a tab, which output then uses for blanks.
    tabs: bool,
    /// The indentation of lines after the first in the paragraph before.
    rest_before: usize,
}

impl Paragraph {
    /// Add the rest of an input line, which starts at a word.
    fn add(
        &mut self,
        input: &mut impl BufRead,
        margin: usize,
        opts: &Options,
        out: &mut impl Write,
    ) -> io::Result<()> {
        self.lines += 1;
        self.rest = margin;
        if self.lines == 1 {
            self.first = margin;
            if opts.tagged {
                // A tagged paragraph of one line has no second line to set
                // the indentation of the rest. Measured: it keeps that of
                // the paragraph before in the file, unless that equals the
                // first line's, when it is 3 for a first line at column 0
                // and 0 otherwise.
                self.rest = if self.rest_before != margin {
                    self.rest_before
                } else if margin == 0 {
                    3
                } else {
                    0
                };
            }
        }
        let mut col = margin;
        let mut last = false;
        while !last {
            let start = col;
            loop {
                let bytes = input.fill_buf()?;
                // Other white space starts a word of its own, with no gap before it.
                let skip = usize::from(self.text.len() == self.size).min(bytes.len());
                let n = bytes[skip..].iter().position(ends_word).map(|n| n + skip);
                let ended = n.is_some() || bytes.is_empty();
                let n = n.unwrap_or(bytes.len());
                self.text.extend_from_slice(&bytes[..n]);
                input.consume(n);
                col += n;
                while self.text.len() > BYTES && !self.words.is_empty() {
                    self.print_part(opts, out, start)?;
                }
                // Only the rest of a longer word takes part in the choice of lines.
                while self.text.len() - self.size > BYTES {
                    if !self.started {
                        self.start(opts, out, self.margin(0))?;
                        self.started = true;
                    }
                    out.write_all(&self.text[..BYTES])?;
                    self.text.drain(..BYTES);
                }
                if ended {
                    break;
                }
            }
            if self.words.len() == WORDS {
                self.print_part(opts, out, col)?;
            }
            let text = &self.text[self.size..];
            let punctuation = text
                .iter()
                .rev()
                .find(|b| !matches!(b, b')' | b']' | b'\'' | b'"'));
            let mut next = col;
            let mut tabs = false;
            take_while(input, blank, |blanks| {
                next = column(next, blanks);
                tabs |= blanks.contains(&b'\t');
            })?;
            self.tabs |= tabs;
            last = line_end(input)?;
            let final_word =
                matches!(punctuation, Some(b'.' | b'?' | b'!')) && (next - col > 1 || last);
            let gap = if opts.uniform || last {
                1 + usize::from(final_word)
            } else {
                next - col
            };
            col = next;
            let abbreviation = !final_word && matches!(punctuation, Some(b'.' | b'?' | b'!'));
            let punctuation =
                !final_word && !abbreviation && text.last().is_some_and(u8::is_ascii_punctuation);
            self.words.push(Word {
                len: text.len(),
                gap,
                opens: matches!(text.first(), Some(b'(' | b'[' | b'\'' | b'"' | b'`')),
                final_word,
                abbreviation,
                punctuation,
            });
            self.size = self.text.len();
        }
        next_line(input)
    }
    /// The state of the word before this one, unless it starts the paragraph.
    fn before(&self, i: usize) -> Option<bool> {
        match i.checked_sub(1) {
            Some(i) => Some(self.words[i].final_word),
            None => self.printed,
        }
    }
    fn margin(&self, start: usize) -> usize {
        if start == 0 && (self.again || self.printed.is_none()) {
            self.first
        } else {
            self.rest
        }
    }

    /// Whether word i ends a sentence. The end of the paragraph ends one, and the end of
    /// a part does not.
    fn ends_sentence(&self, i: usize, part: bool) -> bool {
        self.words[i].final_word || (!part && i + 1 == self.words.len())
    }

    /// What a break after word j costs, in hundredths of a squared column.
    fn after(&self, j: usize, part: bool) -> i64 {
        const LINE: i64 = 4900;
        const SENTENCE: i64 = 2500;
        const PUNCTUATION: i64 = 1600;
        const OPENING: i64 = 1600;
        const ABBREVIATION: i64 = 360_000;
        const FIRST: i64 = 40_000;
        const LAST: i64 = 22_500;
        let (word, next) = (&self.words[j], &self.words[j + 1]);
        let mut cost = LINE;
        let starts = match j.checked_sub(1) {
            Some(k) => self.ends_sentence(k, part),
            None => self.printed == Some(true),
        };
        if self.ends_sentence(j, part) {
            cost -= SENTENCE;
        } else if word.abbreviation {
            cost += ABBREVIATION;
        } else if word.punctuation {
            cost -= PUNCTUATION;
        } else if starts {
            cost += FIRST / (word.len as i64 + 2);
        }
        if next.opens {
            cost -= OPENING;
        } else if self.ends_sentence(j + 1, part) {
            cost += LAST / (next.len as i64 + 2);
        }
        cost
    }

    /// Find the best line from each word on, and return the word before which to stop.
    ///
    /// Choose the breaks working backwards, so each candidate line can use
    /// the best cost of everything after it. The weights were measured
    /// against the reference as a black box (bcapture probes and random
    /// corpora):
    /// - each line but the last costs its squared distance from the goal,
    ///   plus half the squared difference from the length of the line that
    ///   the best continuation starts with, unless that one is last;
    /// - the last line is free;
    /// - a break has a cost of its own, LINE. After a sentence end it earns
    ///   SENTENCE, and after other ASCII punctuation PUNCTUATION; after a
    ///   period that does not end a sentence it costs ABBREVIATION; after
    ///   the first word of a sentence, FIRST / (length + 2);
    /// - a break before a word that opens with a bracket or quote earns
    ///   OPENING; otherwise, before the last word of a sentence it costs
    ///   LAST / (length + 2);
    /// - the first line of a part also costs half the squared difference
    ///   from the length of the line printed before it;
    /// - on equal cost the shorter line wins.
    ///
    /// A single oversize word gets its own line.
    ///
    /// Of a part, the lines from one of them on wait for the text that
    /// follows. That one is the line, of all but the first, whose own cost
    /// and that of the break before it are the lowest together, where each
    /// line is worth LATER more than the one before. This was measured by
    /// watching what the reference prints when a part is full.
    fn breaks(&mut self, opts: &Options, part: bool) -> usize {
        const LATER: i64 = 9;
        let n = self.words.len();
        let square = |a: usize, b: usize| (a.abs_diff(b) as i64).pow(2);
        let mut lines = std::mem::take(&mut self.best);
        lines.clear();
        lines.resize(n + 1, Line::default());
        lines[n].next = n;
        for i in (0..n).rev() {
            let mut col = self.margin(i);
            let mut best = Line {
                cost: i64::MAX,
                ..Line::default()
            };
            let previous = self.previous.filter(|_| i == 0);
            for (w, (j, after)) in self.words[i..].iter().zip((i + 1..).zip(&lines[i + 1..])) {
                col += w.len;
                if j > i + 1 && col >= opts.width {
                    break;
                }
                let mut own = 0;
                if j < n {
                    own = 100 * square(col, opts.goal);
                    if after.next < n {
                        own += 50 * square(col, after.length);
                    }
                }
                if let Some(previous) = previous {
                    own += 50 * square(col, previous);
                }
                let cost = after.cost + own + after.before;
                if cost < best.cost {
                    best.cost = cost;
                    best.own = own;
                    best.next = j;
                    best.length = col;
                }
                col += w.gap;
            }
            if i > 0 {
                best.before = self.after(i - 1, part);
            }
            lines[i] = best;
        }
        let mut end = n;
        if part {
            let (mut start, mut best) = (lines[0].next, i64::MAX);
            while start < n {
                let cost = lines[start].own + lines[start].before;
                if cost <= best {
                    (best, end) = (cost, start);
                }
                best += LATER;
                start = lines[start].next;
            }
        }
        self.best = lines;
        end
    }

    fn spaces(&self, out: &mut impl Write, mut col: usize, end: usize) -> io::Result<()> {
        if self.tabs {
            // One tab that advances just one column saves no space.
            let stop = end / 8 * 8;
            while col < stop && col + 1 != stop {
                out.write_all(b"\t")?;
                col += 8 - col % 8;
            }
        }
        // A tagged paragraph's other lines may start left of the prefix's
        // end; they then start right after it.
        bu_io::pad(out, b' ', end.saturating_sub(col))
    }

    /// Write what precedes the first word of a line.
    fn start(&self, opts: &Options, out: &mut impl Write, margin: usize) -> io::Result<()> {
        self.spaces(out, 0, self.leading)?;
        out.write_all(opts.prefix)?;
        self.spaces(out, self.leading + opts.prefix.len(), margin)
    }
    /// Print a part of a paragraph that is too long to be held, while a line of it is read
    /// up to this column. Measured: with -c and -t, that column is then the indentation of
    /// the lines, and the line that waits for more has that of a first line.
    fn print_part(&mut self, opts: &Options, out: &mut impl Write, col: usize) -> io::Result<()> {
        if opts.crown || opts.tagged && col != self.first {
            self.rest = col;
        }
        self.print(opts, out, true)?;
        self.again = true;
        Ok(())
    }
    /// Write the lines and forget their words. Of a part, keep the words of the lines that
    /// wait for more text.
    fn print(&mut self, opts: &Options, out: &mut impl Write, part: bool) -> io::Result<()> {
        let stop = self.breaks(opts, part);
        let (mut i, mut at) = (0, 0);
        while i < stop {
            let margin = self.margin(i);
            // The text can start farther right than its margin, after a prefix.
            let shift = (self.leading + opts.prefix.len()).saturating_sub(margin);
            let mut col = margin + shift;
            if !std::mem::take(&mut self.started) {
                self.start(opts, out, margin)?;
            }
            let end = self.best[i].next;
            for w in &self.words[i..end] {
                out.write_all(&self.text[at..at + w.len])?;
                at += w.len;
                col += w.len;
                i += 1;
                if i < end {
                    if w.gap == 1 {
                        out.write_all(b" ")?;
                    } else {
                        self.spaces(out, col, col + w.gap)?;
                    }
                    col += w.gap;
                }
            }
            out.write_all(b"\n")?;
            self.previous = Some(col - shift);
        }
        self.printed = self.before(i);
        self.words.drain(..i);
        self.text.drain(..at);
        self.size -= at;
        Ok(())
    }
    fn flush(&mut self, opts: &Options, out: &mut impl Write) -> io::Result<()> {
        self.print(opts, out, false)?;
        // Once a file has shown a tab, later output in it uses tabs too.
        *self = Self {
            // These are empty, and keep their room.
            text: std::mem::take(&mut self.text),
            words: std::mem::take(&mut self.words),
            best: std::mem::take(&mut self.best),
            tabs: self.tabs,
            rest_before: if self.lines > 0 {
                self.rest
            } else {
                self.rest_before
            },
            ..Self::default()
        };
        Ok(())
    }
}

impl Options<'_> {
    fn fill(&self, mut input: impl BufRead, out: &mut impl Write) -> io::Result<()> {
        let mut p = Paragraph::default();
        loop {
            let bytes = input.fill_buf()?;
            if bytes.is_empty() {
                return p.flush(self, out);
            }
            // A line that is there as a whole is read from memory.
            if let Some(n) = bytes.iter().position(|&b| b == b'\n') {
                self.next(&mut p, &mut &bytes[..=n], out)?;
                input.consume(n + 1);
            } else {
                self.next(&mut p, &mut input, out)?;
            }
        }
    }
    /// Read a line.
    fn next(
        &self,
        p: &mut Paragraph,
        input: &mut impl BufRead,
        out: &mut impl Write,
    ) -> io::Result<()> {
        let mut head = Vec::new();
        let found = self.find_prefix(input, &mut head)?;
        let blanks = head.iter().take_while(|b| blank(b)).count();
        let indent = column(0, &head[..blanks]);
        p.tabs |= head[..blanks].contains(&b'\t');
        // Measured: a tab in the prefix counts as one column.
        let mut margin = indent + head.len() - blanks;
        let mut written = margin;
        if found {
            let mut tabs = false;
            take_while(input, blank, |blanks| {
                margin = column(margin, blanks);
                tabs |= blanks.contains(&b'\t');
            })?;
            // The original has seen this tab when it prints the paragraph before.
            p.tabs |= tabs;
            let leading = match self.prefix {
                [] => indent.min(self.lead),
                _ => indent,
            };
            if line_end(input)? {
                if margin > leading {
                    // The original ends this line, even where it is the last and has no end.
                    p.flush(self, out)?;
                    p.spaces(out, 0, leading)?;
                    out.write_all(self.prefix)?;
                    out.write_all(b"\n")?;
                    return next_line(input);
                }
            } else if indent >= self.lead && margin >= leading + self.room {
                return self.line(p, input, leading, margin, out);
            }
        }
        p.flush(self, out)?;
        if blanks < head.len() || !line_end(input)? {
            p.spaces(out, 0, indent)?;
            out.write_all(&head[blanks..])?;
        } else {
            written = margin;
        }
        if !line_end(input)? {
            p.spaces(out, written, margin)?;
        }
        while !line_end(input)? {
            let bytes = input.fill_buf()?;
            let n = bytes.iter().position(|&b| b == b'\n');
            let n = n.unwrap_or(bytes.len());
            out.write_all(&bytes[..n])?;
            input.consume(n);
        }
        if !input.fill_buf()?.is_empty() {
            out.write_all(b"\n")?;
            next_line(input)?;
        }
        Ok(())
    }
    /// Read the indentation and what is there of the prefix. Say whether all of it is.
    fn find_prefix(&self, input: &mut impl BufRead, head: &mut Vec<u8>) -> io::Result<bool> {
        take_while(&mut input.take(INDENT as u64 + 1), blank, |blanks| {
            head.extend_from_slice(blanks);
        })?;
        let indent = head.len();
        if indent > INDENT {
            return Ok(false);
        }
        for b in self.prefix {
            if input.fill_buf()?.first() != Some(b) {
                return Ok(false);
            }
            head.push(*b);
            input.consume(1);
        }
        Ok(true)
    }
    /// Read what follows the prefix, and the blanks after it.
    fn line(
        &self,
        p: &mut Paragraph,
        input: &mut impl BufRead,
        leading: usize,
        margin: usize,
        out: &mut impl Write,
    ) -> io::Result<()> {
        let new_margin = if p.lines == 1 && (self.crown || self.tagged) {
            self.tagged && margin == p.first
        } else {
            margin != p.rest
        };
        if p.lines > 0 && (self.split || new_margin || p.leading != leading) {
            p.flush(self, out)?;
        }
        p.leading = leading;
        p.add(input, margin, self, out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Only the ten bytes past the last whole part count toward the line, as in the
    // reference, which writes the prefix again in the middle of the word.
    #[test]
    fn a_long_word_stays_whole_after_a_prefix() {
        let long = "x".repeat(3 * BYTES + 10);
        let opts = Options {
            width: 75,
            goal: 69,
            prefix: b">",
            room: 2,
            ..Options::default()
        };
        let mut out = Vec::new();
        let input = format!("> one two\n> three {long}. four\n> five\n{long} six\n");
        opts.fill(input.as_bytes(), &mut out).unwrap();
        let expected = format!("> one two three\n> {long}. four five\n{long} six\n");
        assert!(out == expected.as_bytes());
    }
    // GNU fmt 9.7 writes these 131084 bytes.
    #[test]
    fn a_prefix_is_found_after_long_indentation() {
        let opts = Options {
            width: 75,
            goal: 69,
            prefix: b">",
            uniform: true,
            ..Options::default()
        };
        let indent = " ".repeat(64 * 1024 + 1);
        let mut out = Vec::new();
        opts.fill(format!("{indent}>  a   b\n").as_bytes(), &mut out)
            .unwrap();
        assert!(out == format!("{indent}>  a\n{indent}>  b\n").as_bytes());
    }
}
