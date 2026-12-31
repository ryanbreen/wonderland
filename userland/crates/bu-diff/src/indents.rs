//! Where to show a change that could be some lines higher or lower: rather between two parts of
//! a program than in the middle of them.
//!
//! The numbers come from 4,100 changes of random texts like programs in vim 9.1 as a black box,
//! with "indent-heuristic" in the option diffopt: what the lines at both ends of a change look
//! like was weighed until the choices agreed, which they do in 98 of 100 changes.
use super::lines::Rows;

/// How far a line is indented, or nothing for one of blanks.
type Indent = Option<u32>;

/// So many blank lines count at most.
const BLANKS: usize = 5;
/// What it is worth that the lines after both ends are indented less, in tenths.
const LESS_INDENTED: i32 = 107;
const BLANK_BEFORE: i32 = -48;
const BLANK_AFTER: i32 = -30;
const FIRST: i32 = 24;
const LAST: i32 = -70;
/// For a line that is indented more than the one before it, less, or as much: without blank
/// lines between, and with some before the end, after it, or both.
const MORE: [i32; 4] = [-10, 4, 12, 10];
const LESS: [i32; 4] = [31, 12, 22, 29];
const SAME: [i32; 4] = [-2, -9, -1, 11];
const END: i32 = -31;

pub(crate) fn indents<R: Rows>(rows: &R) -> Vec<Indent> {
    let indent = |line: &[u8]| {
        let mut width = 0;
        for byte in line {
            match byte {
                b' ' => width += 1,
                b'\t' => width += 8 - width % 8,
                b'\r' | b'\n' => {}
                _ => return Some(width),
            }
        }
        None
    };
    (0..rows.count()).map(|at| indent(rows.row(at))).collect()
}

/// How far the text after a place is indented, and how badly a change starts or ends there.
fn weigh(rows: &[Indent], at: usize) -> (u32, i32) {
    let after = rows[at..].iter().take(BLANKS + 1);
    let blank_after = after.take_while(|row| row.is_none()).count().min(BLANKS);
    let before = rows[..at].iter().rev().take(BLANKS + 1);
    let blank_before = before.take_while(|row| row.is_none()).count().min(BLANKS);
    let next = rows.get(at + blank_after).copied().flatten();
    let last = at.checked_sub(blank_before + 1);
    let last = last.and_then(|at| rows[at]);
    let kind = usize::from(blank_before > 0) + 2 * usize::from(blank_after > 0);
    let (own, above) = (next.unwrap_or(0), last.unwrap_or(0));
    let mut cost = match own.cmp(&above) {
        _ if at == rows.len() => END,
        std::cmp::Ordering::Greater => MORE[kind],
        std::cmp::Ordering::Less => LESS[kind],
        std::cmp::Ordering::Equal => SAME[kind],
    };
    cost += BLANK_BEFORE * blank_before as i32 + BLANK_AFTER * blank_after as i32;
    if last.is_none() {
        cost += FIRST;
    }
    if next.is_none() {
        cost += LAST;
    }
    (own, cost)
}

/// How many lines higher than the lowest place a change of some rows looks best. It ends before
/// `end`, and can be up to `most` lines higher.
pub(crate) fn higher(rows: &[Indent], end: usize, len: usize, most: usize) -> usize {
    let weigh = |up: usize| {
        let [one, two] = [end - up - len, end - up].map(|at| weigh(rows, at));
        (one.0 + two.0, one.1 + two.1)
    };
    let mut best = most;
    let mut least = weigh(most);
    for up in (0..most).rev() {
        let own = weigh(up);
        let less = (own.0.cmp(&least.0) as i32) * LESS_INDENTED;
        if less + own.1 - least.1 <= 0 {
            (best, least) = (up, own);
        }
    }
    best
}
