//! less(1) `&`: lines that a pattern hides. What a search through the text
//! found out stays with the source, so that a screen does not search again.
use super::{input::Source, options::Options};
use bu_sys::handlers::guard;
use std::io;

/// Whether the line that starts at `start` is hidden.
fn hides(opt: &Options, src: &mut Source, start: usize, end: usize) -> io::Result<bool> {
    let text = src.text(start, end)?;
    for filter in &opt.filters {
        if filter.range(&text, 0)?.is_some() == filter.invert {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The next line from `at` on that is not hidden.
pub fn forward(opt: &Options, src: &mut Source, mut at: usize) -> io::Result<usize> {
    if opt.filters.is_empty() {
        return Ok(at);
    }
    src.hidden.renew(opt.filters_changed);
    // A place inside a line belongs to its start.
    let start = if at < src.len {
        src.prev(at + 1, false)?
    } else {
        at
    };
    let from = start;
    let mut next = start;
    while next < src.len {
        if let Some(end) = src.hidden.after(next) {
            next = end;
            continue;
        }
        let end = src.next(next, false)?;
        if !hides(opt, src, next, end)? || guard::stopping() {
            break;
        }
        // The rest of an unfinished line can still make it match.
        if end == src.len && !src.finished()? {
            return Ok(end);
        }
        next = end;
        src.hidden.add(from, end);
    }
    if next != start {
        at = next;
    }
    Ok(at)
}

/// The end of the last line before `at` that is not hidden, or `floor`.
pub fn backward(opt: &Options, src: &mut Source, at: usize, floor: usize) -> io::Result<usize> {
    if opt.filters.is_empty() {
        return Ok(at);
    }
    src.hidden.renew(opt.filters_changed);
    let mut end = at;
    while end > floor {
        if let Some(start) = src.hidden.before(end) {
            end = start.max(floor);
            continue;
        }
        let start = src.prev(end, false)?;
        let stop = src.next(start, false)?;
        if !hides(opt, src, start, stop)? || guard::stopping() {
            break;
        }
        if stop < src.len || src.finished()? {
            src.hidden.add(start, stop);
        }
        end = start.max(floor);
    }
    Ok(end)
}

/// Runs of hidden lines, as their start and end.
#[derive(Default)]
pub struct Hidden {
    runs: std::collections::BTreeMap<usize, usize>,
    /// Which change of the patterns the runs belong to.
    of: usize,
}
impl Hidden {
    pub fn clear(&mut self) {
        self.runs.clear()
    }
    fn renew(&mut self, change: usize) {
        if self.of != change {
            self.of = change;
            self.clear();
        }
    }
    fn after(&self, at: usize) -> Option<usize> {
        let (_, &end) = self.runs.range(..=at).next_back()?;
        (end > at).then_some(end)
    }
    fn before(&self, at: usize) -> Option<usize> {
        let (&start, &end) = self.runs.range(..at).next_back()?;
        (end >= at).then_some(start)
    }
    /// Add a run, joined with the ones that it touches.
    fn add(&mut self, mut start: usize, mut end: usize) {
        while let Some((&s, &e)) = self.runs.range(..=end).next_back() {
            if e < start {
                break;
            }
            self.runs.remove(&s);
            start = start.min(s);
            end = end.max(e);
        }
        self.runs.insert(start, end);
    }
}

#[cfg(test)]
mod tests {
    use super::Hidden;

    #[test]
    fn runs_that_touch_become_one() {
        let mut hidden = Hidden::default();
        for (start, end) in [(10, 20), (30, 40), (0, 5), (20, 30), (50, 60)] {
            hidden.add(start, end);
        }
        assert_eq!(hidden.runs.len(), 3);
        assert_eq!(hidden.after(10), Some(40));
        assert_eq!(hidden.after(40), None);
        assert_eq!(hidden.after(7), None);
        assert_eq!(hidden.before(40), Some(10));
        assert_eq!(hidden.before(10), None);
        assert_eq!(hidden.before(55), Some(50));
    }
}
