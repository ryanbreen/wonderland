//! The list of commands that came before.
use std::collections::VecDeque;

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
    /// What went since the start: the oldest commands, and any others.
    gone: (usize, usize),
}

/// What an editor compares to see that the places of the commands changed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Stamp {
    /// How many of the oldest commands went.
    pub oldest: usize,
    /// How often others did.
    pub others: usize,
    pub len: usize,
}

impl History {
    pub(crate) fn stamp(&self) -> Stamp {
        Stamp {
            oldest: self.gone.0,
            others: self.gone.1,
            len: self.len(),
        }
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
        self.gone.0 += extra;
        extra
    }

    pub fn push(&mut self, entry: Entry) {
        if self.limit == Some(0) {
            return;
        }
        self.entries.push_back(entry);
        self.dropped += self.cut();
    }

    pub fn remove(&mut self, place: usize) -> Option<Entry> {
        self.gone.1 += 1;
        self.entries.remove(place)
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.dropped = 0;
        self.gone.1 += 1;
    }
}
