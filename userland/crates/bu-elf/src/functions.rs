//! The function around an address, by the symbol table alone.
use crate::{Symbol, RESERVED};

/// The most symbols that one question looks at, so that a damaged table takes no longer.
const LOOK: usize = 4096;

struct Entry {
    section: usize,
    value: u64,
    size: u64,
    label: bool,
    /// The index of the symbol.
    symbol: usize,
}

impl Entry {
    fn covers(&self, address: u64) -> bool {
        address - self.value < self.size
    }

    /// Whether this name of an address goes before another one of the same address.
    fn before(&self, other: &Self, address: u64) -> bool {
        match (self.covers(address), other.covers(address)) {
            (_, false) => self.size > other.size,
            (false, true) => false,
            _ if self.label != other.label => other.label,
            _ => self.size < other.size,
        }
    }
}

pub struct Functions {
    /// By section and address, and in the order of the table.
    all: Vec<Entry>,
    last: usize,
}

impl Functions {
    pub fn new(symbols: &[Symbol], machine: u16) -> Self {
        let mut all: Vec<Entry> = symbols
            .iter()
            .enumerate()
            .filter(|(_, s)| {
                matches!(s.kind(), 0 | 2 | 10)
                    && !matches!(s.shndx, 0 | RESERVED..)
                    && !s.name.is_empty()
                    && !s.mapping()
            })
            .map(|(symbol, s)| Entry {
                section: s.shndx,
                value: s.place(machine).1,
                size: s.size.max(1),
                label: s.kind() == 0,
                symbol,
            })
            .collect();
        all.sort_by_key(|e| (e.section, e.value));
        Self {
            all,
            last: usize::MAX,
        }
    }

    /// The index of the symbol. Up to the end of the function that answered the last
    /// question, only a later symbol of the table with a higher address takes its place.
    pub fn find(&mut self, section: usize, address: u64) -> Option<usize> {
        let end = self
            .all
            .partition_point(|e| (e.section, e.value) <= (section, address));
        let last = self
            .all
            .get(self.last)
            .filter(|e| e.section == section && address >= e.value && e.covers(address));
        let mut best: Option<(usize, &Entry)> = None;
        for (i, e) in self.all[..end].iter().enumerate().rev().take(LOOK) {
            let done = best.is_some_and(|(_, b)| b.value != e.value)
                || last.is_some_and(|l| l.value >= e.value);
            if e.section != section || done {
                break;
            }
            if last.is_some_and(|l| l.symbol > e.symbol) {
                continue;
            }
            // Of two that are alike, the first of the table counts.
            if best.is_none_or(|(_, b)| !b.before(e, address)) {
                best = Some((i, e));
            }
        }
        if let Some((i, _)) = best {
            self.last = i;
        } else {
            last?;
        }
        Some(self.all[self.last].symbol)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn functions(list: &[(u64, u64, bool)]) -> Functions {
        let mut all: Vec<Entry> = list
            .iter()
            .enumerate()
            .map(|(symbol, &(value, size, label))| Entry {
                section: 1,
                value,
                size,
                label,
                symbol,
            })
            .collect();
        all.sort_by_key(|e| e.value);
        Functions {
            all,
            last: usize::MAX,
        }
    }

    fn ask(f: &mut Functions, addresses: &[u64]) -> Vec<usize> {
        addresses.iter().filter_map(|a| f.find(1, *a)).collect()
    }

    #[test]
    fn the_smaller_function_of_an_address_answers_up_to_its_end() {
        let list = [(0, 16, false), (0, 8, false), (0, 1, true)];
        assert_eq!(
            ask(&mut functions(&list), &[0, 4, 8, 12, 20]),
            [1, 1, 0, 0, 0]
        );
        assert_eq!(ask(&mut functions(&list), &[20, 4, 0]), [0, 0, 0]);
    }

    #[test]
    fn the_last_function_stays_unless_a_later_symbol_is_nearer() {
        let first = [(0, 24, false), (4, 1, true)];
        assert_eq!(ask(&mut functions(&first), &[0, 4, 8, 0]), [0, 1, 1, 0]);
        let second = [(4, 1, true), (0, 24, false)];
        assert_eq!(
            ask(&mut functions(&second), &[0, 4, 8, 24, 0]),
            [1, 1, 1, 0, 1]
        );
    }

    #[test]
    fn nothing_is_before_the_first_symbol_or_in_another_section() {
        let mut f = functions(&[(4, 4, false)]);
        assert_eq!(
            (f.find(1, 0), f.find(2, 8), f.find(1, 4)),
            (None, None, Some(0))
        );
    }
}
