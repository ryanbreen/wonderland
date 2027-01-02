//! Paragraphs: moving by them, justifying them, and breaking long lines.
//! What a paragraph is comes from the bookstyle, quotestr, punct, and
//! brackets settings in nanorc(5), and from runs of the pinned nano 8.4.
use super::*;
use std::ops::Range;

const QUOTE: &[u8] = b"^([ \t]*([!#%:;>|}]|//))+";
const PUNCT: &[u8] = b"!.?";
const BRACKETS: &[u8] = b"\"')>]}";

fn blank(c: u8) -> bool {
    matches!(c, b' ' | b'\t')
}
fn indent(line: &[u8]) -> usize {
    line.iter().take_while(|&&c| blank(c)).count()
}
pub(super) struct Shape<'a> {
    o: &'a Config,
    quote: Option<bu_regex::Regex>,
    lines: Vec<&'a [u8]>,
    starts: Vec<usize>,
    /// The first line that is not justified yet, and of the justified one above it the quoting,
    /// the indentation, and whether it starts a paragraph. There is none above if that is blank.
    floor: usize,
    above: Option<(Vec<u8>, Vec<u8>, bool)>,
}
impl<'a> Shape<'a> {
    pub fn new(data: &'a [u8], o: &'a Config) -> Self {
        let mut starts = vec![0];
        starts.extend((0..data.len()).filter(|&i| data[i] == 10).map(|i| i + 1));
        Self {
            o,
            quote: syntax::regex(o.quote.as_deref().unwrap_or(QUOTE), false).ok(),
            lines: data.split(|&c| c == 10).collect(),
            starts,
            floor: 0,
            above: None,
        }
    }
    /// Where a new line starts a paragraph depends on the lines above it as they are after
    /// those are justified.
    pub fn justify_all(&mut self, width: usize, out: &mut Vec<u8>) {
        while self.floor < self.count() {
            let first = self.floor;
            if !self.inside(first) {
                out.extend(self.lines[first]);
                out.push(10);
                (self.floor, self.above) = (first + 1, None);
                continue;
            }
            let begins = self.begins(first);
            let mut end = first + 1;
            while end < self.count() && self.inside(end) && !self.begins(end) {
                end += 1
            }
            let from = out.len();
            self.justify(first..end, width, out);
            let text = out[from..out.len() - 1].to_vec();
            let last = text.rsplit(|&c| c == 10).next().unwrap_or_default();
            let (quote, rest) = last.split_at(self.quoted(last));
            let lead = rest[..indent(rest)].to_vec();
            self.above = Some((quote.to_vec(), lead, begins && !text.contains(&10)));
            self.floor = end
        }
    }
    pub fn line_of(&self, pos: usize) -> usize {
        self.starts.partition_point(|&s| s <= pos) - 1
    }
    pub fn start(&self, line: usize) -> usize {
        self.starts[line]
    }
    pub fn count(&self) -> usize {
        self.lines.len()
    }
    fn quoted(&self, line: &[u8]) -> usize {
        self.quote
            .as_ref()
            .and_then(|r| r.find_bytes(line).ok().flatten())
            .filter(|r| r.start == 0)
            .map_or(0, |r| r.end)
    }
    /// The quoting, and the indentation after it.
    fn lead(&self, line: usize) -> (&'a [u8], &'a [u8]) {
        let text = self.lines[line];
        let (quote, rest) = text.split_at(self.quoted(text));
        (quote, &rest[..indent(rest)])
    }
    /// Whether a line has text besides its quoting.
    pub fn inside(&self, line: usize) -> bool {
        let (quote, indent) = self.lead(line);
        self.lines[line].len() > quote.len() + indent.len()
    }
    /// Whether a line starts a paragraph.
    pub fn begins(&self, line: usize) -> bool {
        if !self.inside(line) {
            return false;
        }
        // Lines up from here with other indentations each start one or not
        // by the line above them, so look for the first that settles it.
        let mut at = line;
        let mut flips = false;
        let known = loop {
            let settled = at == self.floor;
            if at == 0 || settled && self.above.is_none() || !settled && !self.inside(at - 1) {
                break true;
            }
            let (quote, indent) = self.lead(at);
            let (above, over) = match &self.above {
                Some((quote, indent, _)) if settled => (&quote[..], &indent[..]),
                _ => self.lead(at - 1),
            };
            if quote != above {
                break true;
            }
            if self.o.bookstyle && !self.o.indent && !indent.is_empty() {
                break true;
            }
            if indent == over {
                break false;
            }
            if let Some((.., begins)) = self.above.as_ref().filter(|_| settled) {
                break !begins;
            }
            flips = !flips;
            at -= 1;
        };
        known != flips
    }
    /// The lines of the paragraph at a line, or of the next one.
    pub fn at(&self, mut line: usize) -> Option<Range<usize>> {
        while !self.inside(line) {
            line += 1;
            if line == self.count() {
                return None;
            }
        }
        let mut first = line;
        while !self.begins(first) {
            first -= 1
        }
        let mut end = line + 1;
        while end < self.count() && self.inside(end) && !self.begins(end) {
            end += 1
        }
        Some(first..end)
    }
    /// Append the lines of a paragraph, broken at `width`.
    pub fn justify(&self, lines: Range<usize>, width: usize, out: &mut Vec<u8>) {
        let (quote, first) = self.lead(lines.start);
        self.fill(lines, [quote, first].concat(), width, out)
    }
    /// The quoting and the indentation of a line.
    pub fn leading(&self, line: usize) -> usize {
        let (quote, indent) = self.lead(line);
        quote.len() + indent.len()
    }
    /// Append lines as one paragraph whose first line starts with `lead`.
    pub fn fill(&self, lines: Range<usize>, lead: Vec<u8>, width: usize, out: &mut Vec<u8>) {
        let (quote, _) = self.lead(lines.start);
        // The other lines start like the second one there is.
        let next = match lines.start + 1 {
            i if i < lines.end && self.inside(i) => self.lines[i][..self.leading(i)].to_vec(),
            i if i < lines.end => quote.to_vec(),
            _ => lead.clone(),
        };
        let mut text = vec![];
        for i in lines {
            let (quote, indent) = self.lead(i);
            let line = &self.lines[i][quote.len() + indent.len()..];
            if !matches!(text.last(), None | Some(b' ')) {
                text.push(b' ')
            }
            text.extend(line);
        }
        let text = self.squeeze(&text);
        let mut lead = lead;
        let mut rest = &text[..];
        loop {
            let mut line = [&lead[..], rest].concat();
            match break_at(&line, width, lead.len(), self.o.tab) {
                Some(at) => {
                    let at = at + indent(&line[at..]);
                    rest = &rest[at - lead.len()..];
                    line.truncate(at);
                    if self.o.trim {
                        line.truncate(line.trim_ascii_end().len().max(lead.len()))
                    }
                    out.extend(line);
                    out.push(10);
                    if rest.is_empty() {
                        break;
                    }
                    lead.clone_from(&next);
                }
                None => {
                    out.extend(line);
                    out.push(10);
                    break;
                }
            }
        }
    }
    /// Justify marked text as a paragraph of its own: the range to replace,
    /// the new text, and where the cursor goes.
    pub fn region(
        &self,
        data: &[u8],
        r: Range<usize>,
        width: usize,
    ) -> (Range<usize>, Vec<u8>, usize) {
        let row = self.line_of(r.start);
        let lead = data[self.start(row)..][..self.leading(row)].to_vec();
        let inside = r.start > self.start(row) + lead.len();
        let start = if inside { r.start } else { self.start(row) };
        let mut end = r.end;
        let last = self.line_of(end);
        let whole = end == self.start(last);
        if !whole {
            let line = &data[self.start(last)..];
            end = end.max(self.start(last) + self.leading(last));
            end += indent(&line[end - self.start(last)..]);
        }
        let own = Shape::new(&data[start..end], self.o);
        let mut out = vec![];
        if inside {
            out.push(10)
        }
        let first = (0..own.count()).find(|&i| own.inside(i)).unwrap_or(0);
        let lead = if inside {
            lead
        } else {
            own.lines[first][..own.leading(first)].to_vec()
        };
        own.fill(first..own.count(), lead.clone(), width, &mut out);
        let ends = matches!(data.get(end), None | Some(10));
        if !whole && ends {
            out.pop();
        } else if !whole {
            out.extend(&lead)
        }
        let to = start + out.len();
        (start..end, out, to)
    }
    /// One blank between words, and up to two after the end of a sentence.
    fn squeeze(&self, text: &[u8]) -> Vec<u8> {
        let punct = self.o.punct.as_deref().unwrap_or(PUNCT);
        let brackets = self.o.brackets.as_deref().unwrap_or(BRACKETS);
        let mut out: Vec<u8> = Vec::with_capacity(text.len());
        let mut i = 0;
        while i < text.len() {
            if !blank(text[i]) {
                out.push(text[i]);
                i += 1;
                continue;
            }
            let run = indent(&text[i..]);
            i += run;
            let ends = match out.last() {
                Some(c) if punct.contains(c) => true,
                Some(c) if brackets.contains(c) => {
                    out.len() > 1 && punct.contains(&out[out.len() - 2])
                }
                _ => false,
            };
            out.push(b' ');
            if ends && run > 1 {
                out.push(b' ')
            }
        }
        let kept = out.trim_ascii_end().len();
        out.truncate(kept);
        out
    }
}
/// Where to break a line that is wider than `width`: after the last blank
/// that ends no later than there, or else after the first one there is.
/// `from` is the length of what the line starts with that stays.
pub(super) fn break_at(line: &[u8], width: usize, from: usize, tab: usize) -> Option<usize> {
    let mut col = 0;
    let mut last = None;
    for (i, u) in line.unit_indices() {
        let text = &line[i..i + u.width()];
        let next = if text == b"\t" {
            col + tab - col % tab
        } else {
            col + view::glyph(text).1
        };
        if i >= from && blank(line[i]) && (col <= width || last.is_none()) {
            last = Some(i + 1);
            if col > width {
                break;
            }
        }
        col = next;
    }
    // Blanks at the end of a line can go over the width.
    last.filter(|&at| col > width && !line[at..].iter().all(|&c| blank(c)))
}
