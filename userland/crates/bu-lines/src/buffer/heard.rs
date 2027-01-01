//! The changes of a text that a script listens to: Vim's reference manual, listener_add().

/// How many are kept one by one. More of them become one.
const MOST: usize = 200;

/// Lines from a row on, counted from 1, up to the one before `end` changed, and so many more came
/// than went. They changed from the column on.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Change {
    pub row: usize,
    pub end: usize,
    pub added: isize,
    pub col: usize,
}

/// The first byte that two texts of a line do not share.
pub(crate) fn first_other(old: &[u8], new: &[u8]) -> usize {
    let same = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    // Measured: a line that is as it was changed from its start.
    if same == old.len() && same == new.len() {
        0
    } else {
        same
    }
}

/// The changes that nobody was told of yet.
#[derive(Clone, Debug, Default)]
pub(crate) struct Heard {
    pub all: Vec<Change>,
}

impl Heard {
    /// Lines went away at a row, from 0, and others came. The rows of the changes before are where
    /// they are now, so that all of them are right when a script is told.
    pub fn add(&mut self, at: usize, gone: usize, come: usize, col: usize) {
        let added = come as isize - gone as isize;
        if added != 0 {
            let after = at + gone + 1;
            for change in &mut self.all {
                for row in [&mut change.row, &mut change.end] {
                    if *row >= after && (gone > 0 || *row > at + 1) {
                        *row = row.saturating_add_signed(added);
                    }
                }
                change.end = change.end.max(change.row);
            }
        }
        self.all.push(Change {
            row: at + 1,
            end: at + gone + 1,
            added,
            col: col + 1,
        });
        if self.all.len() > MOST {
            self.all = self.whole().into_iter().collect();
        }
    }
    /// All of them as one.
    pub fn whole(&self) -> Option<Change> {
        Some(Change {
            row: self.all.iter().map(|change| change.row).min()?,
            end: self.all.iter().map(|change| change.end).max()?,
            added: self.all.iter().map(|change| change.added).sum(),
            col: 1,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn earlier_changes_keep_to_their_lines() {
        let mut heard = Heard::default();
        heard.add(4, 1, 1, 6);
        heard.add(0, 0, 2, 0);
        let first = Change {
            row: 7,
            end: 8,
            added: 0,
            col: 7,
        };
        assert_eq!(heard.all[0], first);
        heard.add(1, 5, 0, 0);
        assert_eq!(heard.all[0].row, 2);
        for row in 0..1000 {
            heard.add(row, 0, 1, 0);
        }
        assert!(heard.all.len() <= MOST);
        assert_eq!(heard.whole().map(|all| all.added), Some(997));
    }
}
