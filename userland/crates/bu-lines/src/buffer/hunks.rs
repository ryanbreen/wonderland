//! Which rows of a text are others than in a copy of it that was made before.
use std::ops::Range;

/// Rows in the place of others. All rows between two hunks are as they were.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Hunk {
    /// The first row, from 0, in the text as it is now.
    pub at: usize,
    pub old: usize,
    pub new: usize,
}

impl Hunk {
    pub fn rows(&self) -> Range<usize> {
        self.at..self.at + self.new
    }
}

/// So many can be apart. With more, the closest ones become one with what is between them, so
/// that a command that changes every tenth line does not make a list as long as the text.
const MOST: usize = 64;

/// None while there is no copy to compare with.
#[derive(Clone, Debug, Default)]
pub(crate) struct Hunks(Option<Vec<Hunk>>);

impl Hunks {
    /// The copy has the text as it is now.
    pub fn restart(&mut self) {
        self.0 = Some(Vec::new());
    }
    pub fn get(&self) -> Option<&[Hunk]> {
        self.0.as_deref()
    }
    /// Some rows went away, and others came in their place.
    pub fn note(&mut self, at: usize, gone: usize, new: usize) {
        let Some(hunks) = &mut self.0 else { return };
        let first = hunks.partition_point(|hunk| hunk.rows().end < at);
        let touched = hunks[first..].partition_point(|hunk| hunk.at <= at + gone);
        let touched = first..first + touched;
        // One hunk for all that the edit reaches, with the rows as they were before it.
        let mut rows = at..at + gone;
        let (mut old, mut now) = (0, 0);
        for hunk in &hunks[touched.clone()] {
            rows = rows.start.min(hunk.at)..rows.end.max(hunk.rows().end);
            old += hunk.old;
            now += hunk.new;
        }
        let whole = Hunk {
            at: rows.start,
            old: rows.len() - now + old,
            new: rows.len() - gone + new,
        };
        hunks.splice(touched, [whole]);
        for hunk in &mut hunks[first + 1..] {
            hunk.at = hunk.at - gone + new;
        }
        if hunks.len() > MOST {
            Self::join(hunks);
        }
    }
    /// Make fewer hunks, about half as many.
    fn join(hunks: &mut Vec<Hunk>) {
        let gap = |pair: &[Hunk]| pair[1].at - pair[0].rows().end;
        let mut gaps: Vec<_> = hunks.windows(2).map(gap).collect();
        let middle = gaps.len() / 2;
        let least = *gaps.select_nth_unstable(middle).1;
        let mut joined: Vec<Hunk> = Vec::with_capacity(MOST + 1);
        for hunk in hunks.drain(..) {
            match joined.last_mut() {
                Some(last) if hunk.at - last.rows().end <= least => {
                    let gap = hunk.at - last.rows().end;
                    last.old += gap + hunk.old;
                    last.new += gap + hunk.new;
                }
                _ => joined.push(hunk),
            }
        }
        *hunks = joined;
    }
}
