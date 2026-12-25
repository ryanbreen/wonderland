//! The list of commands that came before.
use std::{collections::VecDeque, ops::Range};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    pub text: Vec<u8>,
    /// When it was read, in seconds since the epoch.
    pub time: Option<i64>,
    /// What it was before the editor changed it.
    pub original: Option<Vec<u8>>,
}

impl Entry {
    pub fn new(text: &[u8], time: Option<i64>) -> Self {
        Self {
            text: text.to_vec(),
            time,
            original: None,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct History {
    entries: VecDeque<Entry>,
    /// How many commands the limit has pushed out.
    dropped: usize,
    limit: Option<usize>,
    /// There was a command once, or a call to forget them.
    begun: bool,
    /// The places of the commands that went since `forget`, one change after
    /// the other.
    gone: Vec<Range<usize>>,
    /// What starts a comment, which has no words, or 0.
    pub comment: u8,
}

/// What an editor compares to see that the places of the commands changed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Stamp {
    /// How often some commands went.
    changes: usize,
    len: usize,
}

impl History {
    pub(crate) fn stamp(&self) -> Stamp {
        Stamp {
            changes: self.gone.len(),
            len: self.len(),
        }
    }

    /// Begin with a new editor, which asks only about later changes.
    pub fn forget(&mut self) {
        self.gone.clear();
    }

    /// Where the command at a place is now, and whether it is still there. If
    /// not, the place is that of the one after it.
    pub(crate) fn follow(&self, old: Stamp, mut place: usize) -> (usize, bool) {
        if place >= old.len {
            return (self.len(), true);
        }
        let mut stays = true;
        for gone in &self.gone[old.changes..] {
            stays &= !gone.contains(&place);
            place -= place.min(gone.end).saturating_sub(gone.start);
        }
        (place, stays)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The number of the oldest command.
    pub fn base(&self) -> usize {
        self.dropped + 1
    }

    /// The command at a place, which starts from zero.
    pub fn get(&self, place: usize) -> Option<&Entry> {
        self.entries.get(place)
    }

    pub fn get_mut(&mut self, place: usize) -> Option<&mut Entry> {
        self.entries.get_mut(place)
    }

    pub fn text(&self, place: usize) -> Option<&[u8]> {
        self.get(place).map(|entry| &entry.text[..])
    }

    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &Entry> + ExactSizeIterator {
        self.entries.iter()
    }

    pub fn limit(&self) -> Option<usize> {
        self.limit
    }

    /// Keep at most so many commands. If that drops some, the numbers start
    /// again with how many those are.
    pub fn set_limit(&mut self, limit: Option<usize>) {
        self.limit = limit;
        let extra = self.cut();
        if extra > 0 {
            self.dropped = extra - 1;
        }
    }

    fn cut(&mut self) -> usize {
        let extra = self
            .entries
            .len()
            .saturating_sub(self.limit.unwrap_or(usize::MAX));
        self.entries.drain(..extra);
        if extra > 0 {
            self.gone.push(0..extra);
        }
        extra
    }

    pub fn push(&mut self, entry: Entry) {
        if self.limit == Some(0) {
            return;
        }
        self.begun = true;
        self.entries.push_back(entry);
        self.dropped += self.cut();
    }

    pub fn remove(&mut self, place: usize) -> Option<Entry> {
        let entry = self.entries.remove(place)?;
        self.gone.push(place..place + 1);
        Some(entry)
    }

    pub fn clear(&mut self) {
        self.gone.push(0..self.len());
        self.entries.clear();
        self.dropped = 0;
        self.begun = true;
    }

    /// A key that wants an older command has nothing to complain about before
    /// there is a history.
    pub(crate) fn has_begun(&self) -> bool {
        self.begun
    }
}
