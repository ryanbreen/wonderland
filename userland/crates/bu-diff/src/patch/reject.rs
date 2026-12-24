//! The rejected hunks of patch(1), rewritten for a reject file. Every form
//! carries the hunk's own lines, in the direction patch was applying them.
use super::*;
use crate::render::MISSING;

/// The layout of a rewritten hunk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    Unified,
    Context,
    /// Two bare ranges with their lines, for a hunk that has no context.
    Plain,
}

/// Rows both sides share, or rows of one side that replace those of the other.
pub(super) enum Group {
    Kept(Range<usize>, Range<usize>),
    Changed(Range<usize>, Range<usize>),
}
pub(super) fn groups(old: &[(bool, &[u8])], new: &[(bool, &[u8])]) -> Vec<Group> {
    let run = |rows: &[(bool, &[u8])], at: usize, kept: bool| {
        at + rows[at..].iter().take_while(|r| r.0 == kept).count()
    };
    let (mut i, mut j) = (0, 0);
    let mut found = Vec::new();
    while i < old.len() || j < new.len() {
        let (a, b) = (run(old, i, false), run(new, j, false));
        if a > i || b > j {
            found.push(Group::Changed(i..a, j..b));
        }
        // The other side may start its next change before this side does.
        let kept = (run(old, a, true) - a).min(run(new, b, true) - b);
        if kept > 0 {
            found.push(Group::Kept(a..a + kept, b..b + kept));
        } else if a == i && b == j {
            break;
        }
        (i, j) = (a + kept, b + kept);
    }
    found
}

fn row(out: &mut Vec<u8>, mark: &[u8], line: &[u8]) {
    out.extend(mark);
    out.extend(line);
    if !line.ends_with(b"\n") {
        out.push(b'\n');
        out.extend(MISSING);
    }
}

/// Write the hunks named by `picked`, which holds one-based numbers. `shifts`
/// has the net number of lines that the hunks before each hunk added.
pub fn rewrite(
    delta: &[u8],
    picked: &[usize],
    shifts: &[isize],
    reverse: bool,
    style: Style,
) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    for (n, mut h) in (1..).zip(parse(delta)?) {
        if picked.binary_search(&n).is_err() {
            continue;
        }
        if reverse {
            std::mem::swap(&mut h.old, &mut h.new);
        }
        let shift = shifts.get(n - 1).copied().unwrap_or(0);
        let place = |side: &Side| {
            let first = side.range.start.saturating_add_signed(shift);
            (first, side.range.len())
        };
        let groups = groups(&h.old.rows, &h.new.rows);
        let title = h.title;
        if style == Style::Unified {
            let range = |side| match place(side) {
                (at, 0) => format!("{at},0"),
                (at, 1) => format!("{}", at + 1),
                (at, n) => format!("{},{n}", at + 1),
            };
            out.extend(format!("@@ -{} +{} @@", range(&h.old), range(&h.new)).bytes());
            out.extend(title);
            out.push(b'\n');
            for group in groups {
                match group {
                    Group::Kept(a, _) => {
                        h.old.rows[a].iter().for_each(|r| row(&mut out, b" ", r.1))
                    }
                    Group::Changed(a, b) => {
                        h.old.rows[a].iter().for_each(|r| row(&mut out, b"-", r.1));
                        h.new.rows[b].iter().for_each(|r| row(&mut out, b"+", r.1));
                    }
                }
            }
            continue;
        }
        let range = |side| match place(side) {
            (_, 0) => "0".into(),
            (at, 1) => format!("{}", at + 1),
            (at, n) => format!("{},{}", at + 1, at + n),
        };
        let (head, tail) = if style == Style::Plain {
            ("", " -----")
        } else {
            (" ****", " ----")
        };
        out.extend(b"***************");
        out.extend(title);
        for old in [true, false] {
            let (side, tail, sign, mark) = if old {
                (&h.old, head, b"- ", "\n***")
            } else {
                (&h.new, tail, b"+ ", "---")
            };
            out.extend(format!("{mark} {}{tail}\n", range(side)).bytes());
            for group in &groups {
                let (rows, mark) = match group {
                    Group::Kept(a, b) => (if old { a } else { b }, b"  "),
                    Group::Changed(a, b) => {
                        let both = style == Style::Context && !a.is_empty() && !b.is_empty();
                        (if old { a } else { b }, if both { b"! " } else { sign })
                    }
                };
                side.rows[rows.clone()]
                    .iter()
                    .for_each(|r| row(&mut out, mark, r.1));
            }
        }
    }
    Ok(out)
}
