//! The lines of a file. Only those between the common ends of two files are split at first,
//! because most of what a comparison says needs no others.
use bu_bytes::{find_byte, find_last_byte};
use bu_sys::places;
use std::{borrow::Cow, cell::OnceCell, ops::Index, ops::Range};

/// Rows that can be asked for by number.
pub trait Rows {
    fn count(&self) -> usize;
    fn row(&self, at: usize) -> &[u8];
}

/// Rows that lie one behind the other in a text. There is one more start than there are rows:
/// the end of the last one.
pub struct Part<'a> {
    pub text: &'a [u8],
    pub starts: &'a [usize],
}
impl Rows for Part<'_> {
    fn count(&self) -> usize {
        self.starts.len() - 1
    }
    #[inline(always)]
    fn row(&self, at: usize) -> &[u8] {
        &self.text[self.starts[at]..self.starts[at + 1]]
    }
}
impl Rows for &[&[u8]] {
    fn count(&self) -> usize {
        self.len()
    }
    #[inline(always)]
    fn row(&self, at: usize) -> &[u8] {
        self[at]
    }
}

/// Where the lines within `part` start, and where the last one ends. The part has whole lines.
fn starts(text: &[u8], part: Range<usize>) -> Vec<usize> {
    let part = part.start..part.end.max(part.start);
    let inside = &text[part.clone()];
    let mut starts = Vec::with_capacity(places::count(inside, b'\n') + 2);
    starts.push(part.start);
    places::each(inside, b'\n', |at| starts.push(part.start + at + 1));
    if starts.last() != Some(&part.end) {
        starts.push(part.end);
    }
    starts
}

/// The lines of a file, each with its newline.
pub fn rows(text: &[u8]) -> Vec<&[u8]> {
    let starts = starts(text, 0..text.len());
    starts
        .windows(2)
        .map(|ends| &text[ends[0]..ends[1]])
        .collect()
}

/// The lines of one of two files that were compared, each with its newline.
pub struct Lines<'a> {
    text: Cow<'a, [u8]>,
    /// How many lines are before the ones that are split.
    before: usize,
    len: usize,
    middle: Vec<usize>,
    all: OnceCell<Vec<usize>>,
}

impl Lines<'_> {
    pub fn len(&self) -> usize {
        self.len
    }
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
    /// The bytes of some lines, one behind the other.
    pub fn text(&self, lines: Range<usize>) -> &[u8] {
        if lines.is_empty() {
            return &[];
        }
        let inside = lines.start >= self.before && lines.end - self.before < self.middle.len();
        let (starts, first) = if inside {
            (&self.middle, self.before)
        } else if lines == (0..self.len) {
            return &self.text;
        } else {
            let all = || starts(&self.text, 0..self.text.len());
            (self.all.get_or_init(all), 0)
        };
        &self.text[starts[lines.start - first]..starts[lines.end - first]]
    }
    pub fn iter(&self, lines: Range<usize>) -> impl DoubleEndedIterator<Item = &[u8]> {
        lines.map(|at| &self[at])
    }
    /// How many lines are before those between the common ends.
    pub(crate) fn before(&self) -> usize {
        self.before
    }
    /// The lines between the common ends.
    pub(crate) fn middle(&self) -> Part<'_> {
        Part {
            text: &self.text,
            starts: &self.middle,
        }
    }
}
impl Index<usize> for Lines<'_> {
    type Output = [u8];
    fn index(&self, at: usize) -> &[u8] {
        self.text(at..at + 1)
    }
}

/// How many bytes two texts share at their start.
fn shared(one: &[u8], other: &[u8]) -> usize {
    const BLOCK: usize = 4096;
    let blocks = one.chunks_exact(BLOCK).zip(other.chunks_exact(BLOCK));
    let whole = BLOCK * blocks.take_while(|(x, y)| x == y).count();
    let rest = one[whole..].iter().zip(&other[whole..]);
    whole + rest.take_while(|(x, y)| x == y).count()
}

/// How many bytes they share at their end.
fn shared_end(one: &[u8], other: &[u8]) -> usize {
    const BLOCK: usize = 4096;
    let blocks = one.rchunks_exact(BLOCK).zip(other.rchunks_exact(BLOCK));
    let whole = BLOCK * blocks.take_while(|(x, y)| x == y).count();
    let rest = |text: &[u8]| text.len() - whole;
    let (x, y) = (&one[..rest(one)], &other[..rest(other)]);
    let rest = x.iter().rev().zip(y.iter().rev());
    whole + rest.take_while(|(x, y)| x == y).count()
}

/// Split two files, but for the lines that both have at their ends. `horizon` of those at each
/// end are split too.
pub fn split<'a>(texts: [Cow<'a, [u8]>; 2], horizon: usize) -> [Lines<'a>; 2] {
    let [one, other] = texts.each_ref().map(|text| &text[..]);
    let size = |text: &[u8]| text.len();
    let mut start = shared(one, other);
    // A line is common when all of it is, with its newline. The last one may lack that.
    if start != size(one) || start != size(other) {
        start = find_last_byte(&one[..start], b'\n').map_or(0, |at| at + 1);
    }
    let mut end = shared_end(&one[start..], &other[start..]);
    let begins = |text: &[u8]| {
        let at = size(text) - end;
        at == start || text[at - 1] == b'\n'
    };
    if end > 0 && !(begins(one) && begins(other)) {
        let part = &one[size(one) - end..];
        end -= find_byte(part, b'\n').map_or(end, |at| at + 1);
    }
    let count = |text: &[u8]| {
        places::count(text, b'\n') + usize::from(!text.is_empty() && !text.ends_with(b"\n"))
    };
    let mut before = count(&one[..start]);
    for _ in 0..horizon {
        if start == 0 {
            break;
        }
        // The line before ends with a newline, unless it is the last one of both files.
        start = find_last_byte(&one[..start - 1], b'\n').map_or(0, |at| at + 1);
        before -= 1;
    }
    for _ in 0..horizon {
        if end == 0 {
            break;
        }
        let part = &one[size(one) - end..];
        end -= find_byte(part, b'\n').map_or(end, |at| at + 1);
    }
    let after = count(&one[size(one) - end..]);
    texts.map(|text| {
        let middle = starts(&text, start..text.len() - end);
        Lines {
            before,
            len: before + middle.len() - 1 + after,
            middle,
            text,
            all: OnceCell::new(),
        }
    })
}

#[test]
fn the_ends_are_those_of_a_line_by_line_search() {
    let texts = [
        "",
        "a",
        "a\n",
        "a\nb",
        "a\nb\n",
        "b\na\n",
        "\n",
        "\n\n",
        "\n\n\n",
        "xa\nb\n",
        "a\n\nb\n",
        "a\nb\na\nb\n",
        "a\nb\na\nb",
        "b\nb\nb\nb\nb\n",
        "b\nb\nb\n",
        "ab\nb\nb\nb",
    ];
    for (one, other) in texts
        .iter()
        .flat_map(|one| texts.map(|other| (*one, other)))
    {
        let plain = [one, other].map(|text| text.split_inclusive('\n').collect::<Vec<_>>());
        let [x, y] = &plain;
        let start = x.iter().zip(y).take_while(|(x, y)| x == y).count();
        let rest = x[start..].iter().rev().zip(y[start..].iter().rev());
        let end = rest.take_while(|(x, y)| x == y).count();
        for horizon in [0, 1, 2, 9] {
            let [before, after] = [start, end].map(|n| n.saturating_sub(horizon));
            let lines = split([one, other].map(|text| text.as_bytes().into()), horizon);
            for (lines, plain) in lines.iter().zip(&plain) {
                assert_eq!(lines.len(), plain.len(), "{one:?} {other:?} {horizon}");
                assert_eq!(lines.before(), before, "{one:?} {other:?} {horizon}");
                let middle = lines.middle();
                let middle = (0..middle.count()).map(|at| middle.row(at));
                let wanted = plain[before..plain.len() - after].iter();
                assert!(middle.eq(wanted.map(|line| line.as_bytes())));
                assert!(lines
                    .iter(0..plain.len())
                    .eq(plain.iter().map(|line| line.as_bytes())));
            }
        }
    }
    // Longer than a block.
    let long = "line\n".repeat(3000);
    let other = format!("{}LINE\n{}", &long[..5000], &long[5005..]);
    let [one, other] = split([long.as_bytes().into(), other.as_bytes().into()], 0);
    assert_eq!((one.before(), one.middle().count()), (1000, 1));
    assert_eq!(
        (&one[1000], &other[1000], one.len()),
        (&b"line\n"[..], &b"LINE\n"[..], 3000)
    );
}
