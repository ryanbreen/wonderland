//! Lines of a tree: the branches between labels, and the cut at the terminal's edge.
use std::io::Write;

/// A byte that stands for the space in front of an argument until the line is cut. Labels
/// and arguments spell out control characters, so it is in neither.
const ARGUMENT: u8 = 0;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Lineart {
    #[default]
    Ascii,
    Vt100,
    Unicode,
}
impl Lineart {
    /// An only child, the first of several, one with others after it, the last, and the
    /// line that passes by.
    fn joints(self) -> [&'static str; 5] {
        match self {
            Self::Ascii => ["---", "-+-", "|-", "`-", "| "],
            // The line-drawing set of the VT100, between the codes that select it and ASCII.
            Self::Vt100 => [
                "\x1b(0\x0fqqq\x1b(B",
                "\x1b(0\x0fqwq\x1b(B",
                "\x1b(0\x0ftq\x1b(B",
                "\x1b(0\x0fmq\x1b(B",
                "\x1b(0\x0fx\x1b(B ",
            ],
            Self::Unicode => ["───", "─┬─", "├─", "└─", "│ "],
        }
    }
}

#[derive(PartialEq, Eq)]
pub(crate) struct Line {
    pub(crate) text: Vec<u8>,
    /// The cell where the branch of this line leaves the one above it. Nothing of the line
    /// is worth showing when that is past the edge.
    pub(crate) branch: usize,
}
pub(crate) type Lines = Vec<Line>;

/// Where the children of a label go.
pub(crate) enum Below {
    /// The first one on the label's line, after this many cells.
    Beside(usize),
    /// Each on a line of its own, this many cells in.
    Under(usize),
}

/// The label with its children, which come with the number of equal ones that each stands
/// for.
pub(crate) fn join(
    label: Vec<u8>,
    below: &Below,
    children: Vec<(usize, Lines)>,
    art: Lineart,
) -> Lines {
    let mut rows = vec![Line {
        text: label,
        branch: 0,
    }];
    let count = children.len();
    let [single, first, middle, end, bar] = art.joints();
    for (i, (copies, child)) in children.into_iter().enumerate() {
        let more = i + 1 < count;
        let prefix = if copies > 1 {
            format!("{copies}*[")
        } else {
            String::new()
        };
        for (j, line) in child.into_iter().enumerate() {
            let (inline, indent, beside) = match below {
                Below::Beside(width) => (i == 0 && j == 0, width + 1, true),
                Below::Under(indent) => (false, *indent, false),
            };
            let (mut row, branch) = match rows.pop_if(|_| inline) {
                Some(parent) => (parent.text, 0),
                None if !beside => (vec![b' '; indent], 0),
                None if j == 0 => (vec![b' '; indent], indent),
                None => (vec![b' '; indent], indent + 2 + prefix.len() + line.branch),
            };
            let joint = match (inline, j == 0, more) {
                (true, _, true) => first,
                (true, _, false) => single,
                (_, true, true) => middle,
                (_, true, false) => end,
                (_, _, true) => bar,
                _ => "  ",
            };
            row.extend(joint.as_bytes());
            if j == 0 {
                row.extend(prefix.as_bytes())
            } else {
                row.resize(row.len() + prefix.len(), b' ')
            }
            row.extend(line.text);
            // The reference closes the bracket on every line.
            if copies > 1 {
                row.push(b']')
            }
            rows.push(Line { text: row, branch });
        }
    }
    rows
}

pub(crate) fn escape(out: &mut Vec<u8>, bytes: &[u8]) {
    for &b in bytes {
        match b {
            b'\\' => out.extend(b"\\\\"),
            32..=126 => out.push(b),
            _ => write!(out, "\\{b:03o}").unwrap(),
        }
    }
}

pub(crate) fn argument(out: &mut Vec<u8>, bytes: &[u8]) {
    out.push(ARGUMENT);
    escape(out, bytes);
}

/// The bytes of the cell, or of the terminal's code, at the start of `line`, and whether it
/// is a cell.
fn next(line: &[u8]) -> (usize, bool) {
    let code = match line {
        [0x1b, b'(', _, ..] => 3,
        [0x1b, b'[', rest @ ..] => rest
            .iter()
            .position(|&b| b == b'm')
            .map_or(line.len(), |n| n + 3),
        [0x0f, ..] => 1,
        _ => {
            let more = line[1..].iter().take_while(|&&b| b & 0xc0 == 0x80);
            return (1 + more.count(), true);
        }
    };
    (code, false)
}

pub(crate) fn cells(mut line: &[u8]) -> usize {
    let mut count = 0;
    while !line.is_empty() {
        let (len, cell) = next(line);
        count += usize::from(cell);
        line = &line[len..];
    }
    count
}

/// Cut a line that reaches the last cell of `width`, where a + then stands.
fn cut(line: &mut Vec<u8>, width: usize) {
    if cells(line) < width {
        return;
    }
    let (mut at, mut count) = (0, 0);
    let (mut styled, mut drawing) = (false, false);
    while count + 1 < width || !next(&line[at..]).1 {
        let (len, cell) = next(&line[at..]);
        match &line[at..at + len] {
            b"\x1b[0m" => styled = false,
            [0x1b, b'[', ..] => styled = true,
            b"\x1b(0" => drawing = true,
            b"\x1b(B" => drawing = false,
            _ => {}
        }
        count += usize::from(cell);
        at += len;
    }
    line.truncate(at);
    if drawing {
        line.extend(b"\x1b(B");
    }
    if styled {
        line.extend(b"\x1b[0m");
    }
    line.push(b'+');
}

/// The line for a terminal of `width` cells. Arguments end in dots when the next one would
/// leave no room for them.
pub(crate) fn fit(line: &[u8], width: Option<usize>) -> Vec<u8> {
    let mut parts = line.split(|&b| b == ARGUMENT);
    let mut out = parts.next().unwrap_or_default().to_vec();
    let mut used = cells(&out);
    for part in parts {
        let len = 1 + part.len();
        let dots = width.is_some_and(|width| used + len < width && used + len + 4 >= width);
        out.push(b' ');
        if dots {
            out.extend(b"...");
            break;
        }
        out.extend(part);
        used += len;
        if width.is_some_and(|width| used >= width) {
            break;
        }
    }
    if let Some(width) = width {
        cut(&mut out, width);
    }
    out
}
