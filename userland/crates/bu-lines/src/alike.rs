//! Which lines of texts that differ belong beside each other: linematch of the option diffopt.
//!
//! Measured: the bytes that two lines have in the same order count, and the lines are placed
//! so that all of these together are the most. Of places that are as good, those with the fewest
//! turns between lines that are side by side and lines that are alone are taken. Of three or more
//! lines side by side it is twice what two of them have in common on average.

/// The bytes of a line that count.
const LONGEST: usize = 800;
/// The steps that finding the places may take. Texts with more keep their lines as they are.
const MOST_STEPS: usize = 4_000_000;

/// How many bytes two lines have in the same order.
fn shared(one: &[u8], two: &[u8]) -> u32 {
    let mut row = vec![0u32; two.len() + 1];
    for a in one {
        let mut before = 0;
        for (at, b) in two.iter().enumerate() {
            let above = row[at + 1];
            row[at + 1] = match a == b {
                true => before + 1,
                false => above.max(row[at]),
            };
            before = above;
        }
    }
    row[two.len()]
}

/// The best way to a cell whose last row has a line of certain texts: what the lines have in
/// common, the turns, and those texts as bits.
#[derive(Clone, Copy, PartialEq)]
struct Way {
    score: u32,
    turns: u32,
    last: u8,
}
impl Way {
    /// Go on with a row for some texts.
    fn then(self, kind: u8, more: u32) -> Self {
        Self {
            score: self.score + more,
            turns: self.turns + u32::from(self.last != 0 && self.last != kind),
            last: kind,
        }
    }
    fn is_better(&self, than: &Self) -> bool {
        self.score > than.score || self.score == than.score && self.turns < than.turns
    }
}

/// How the lines of several texts are placed: for each row which of the texts have a line there,
/// as bits, and how many rows are alike one after another. None when there are too many of them.
pub(crate) fn placed(texts: &[Vec<Vec<u8>>]) -> Option<Vec<(u8, usize)>> {
    let sizes: Vec<usize> = texts.iter().map(|text| text.len() + 1).collect();
    let cells = sizes
        .iter()
        .try_fold(1usize, |all, size| all.checked_mul(*size))?;
    let kinds = 1usize.checked_shl(texts.len() as u32)?;
    if texts.len() > 8 || cells.checked_mul(kinds)?.checked_mul(kinds)? > MOST_STEPS {
        return None;
    }
    let bytes = |line: &Vec<u8>| line[..line.len().min(LONGEST)].to_vec();
    let lines: Vec<Vec<Vec<u8>>> = texts
        .iter()
        .map(|text| text.iter().map(bytes).collect())
        .collect();
    // What each two lines of two texts have in common.
    let mut pairs = Vec::new();
    for a in 0..texts.len() {
        for b in a + 1..texts.len() {
            let row = |one: &Vec<u8>| lines[b].iter().map(|two| shared(one, two)).collect();
            pairs.push((a, b, lines[a].iter().map(row).collect::<Vec<Vec<u32>>>()));
        }
    }
    let mut steps = vec![1usize; texts.len()];
    for at in 1..texts.len() {
        steps[at] = steps[at - 1] * sizes[at - 1];
    }
    // Rows with the first text go before those without it, and so on.
    let mut order: Vec<u8> = (1..kinds).map(|kind| kind as u8).collect();
    order.sort_by_key(|kind| std::cmp::Reverse(kind.reverse_bits()));
    let start = Way {
        score: 0,
        turns: 0,
        last: 0,
    };
    let mut all: Vec<Vec<Way>> = vec![Vec::new(); cells];
    all[0].push(start);
    let mut at = vec![0usize; texts.len()];
    for cell in 1..cells {
        for (place, size) in at.iter_mut().zip(&sizes) {
            *place += 1;
            if *place < *size {
                break;
            }
            *place = 0;
        }
        for &kind in &order {
            let has = |text: usize| kind >> text & 1 == 1;
            if (0..texts.len()).any(|text| has(text) && at[text] == 0) {
                continue;
            }
            let own: u32 = pairs
                .iter()
                .filter(|(a, b, _)| has(*a) && has(*b))
                .map(|(a, b, common)| common[at[*a] - 1][at[*b] - 1])
                .sum();
            let own = match kind.count_ones() {
                0..=2 => own,
                many => own * 4 / (many * (many - 1)),
            };
            let way = best(&all[before(cell, kind, &steps)], kind)?;
            all[cell].push(way.then(kind, own));
        }
    }
    let mut rows: Vec<(u8, usize)> = Vec::new();
    let (mut cell, mut after) = (cells - 1, 0);
    while cell > 0 {
        // The first row that is looked for has none after it.
        let way = match after {
            0 => first(&all[cell])?,
            _ => best(&all[cell], after)?,
        };
        after = way.last;
        match rows.last_mut() {
            Some((last, count)) if *last == after => *count += 1,
            _ => rows.push((after, 1)),
        }
        cell = before(cell, after, &steps);
    }
    rows.reverse();
    Some(rows)
}

/// The cell that a row for some texts comes from.
fn before(cell: usize, kind: u8, steps: &[usize]) -> usize {
    let taken = steps.iter().enumerate();
    let taken = taken.filter(|(text, _)| kind >> text & 1 == 1);
    cell - taken.map(|(_, step)| step).sum::<usize>()
}
/// The best way of a cell. Of those that are as good the first one.
fn first(ways: &[Way]) -> Option<Way> {
    let better = |best: Way, way: &Way| if way.is_better(&best) { *way } else { best };
    ways.iter().copied().reduce(|best, way| better(best, &way))
}
/// The one that is best with a row for some texts after it.
fn best(ways: &[Way], kind: u8) -> Option<Way> {
    let after = |way: &Way| way.then(kind, 0);
    let mut best: Option<Way> = None;
    for way in ways {
        if best.is_none_or(|best| after(way).is_better(&after(&best))) {
            best = Some(*way);
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_beside_those_that_are_most_like_them() {
        let text = |lines: &[&str]| lines.iter().map(|line| line.as_bytes().to_vec()).collect();
        let tried = |texts: &[&[&str]]| placed(&texts.iter().map(|t| text(t)).collect::<Vec<_>>());
        assert_eq!(
            tried(&[&["abc"], &["xx", "abd"]]),
            Some(vec![(2, 1), (3, 1)])
        );
        assert_eq!(
            tried(&[&["abc"], &["abd", "xx"]]),
            Some(vec![(3, 1), (2, 1)])
        );
        // As good: the last one, and without a turn more.
        assert_eq!(tried(&[&["a"], &["ab", "ac"]]), Some(vec![(2, 1), (3, 1)]));
        assert_eq!(
            tried(&[&["a"], &["ab", "ac", "d"]]),
            Some(vec![(3, 1), (2, 2)])
        );
        assert_eq!(
            tried(&[&["one"], &["one!", "2"], &["2?"]]),
            Some(vec![(3, 1), (6, 1)])
        );
        assert_eq!(tried(&[&["a"; 3000], &["b"; 3000]]), None);
    }
}
