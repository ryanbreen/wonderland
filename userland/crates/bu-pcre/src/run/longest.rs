//! The longest match of a text, wherever it starts, and the first of them where two are as long.
use super::*;

/// What was found so far: the start and the end of the longest match, and its groups.
#[derive(Default)]
pub(super) struct Longest {
    on: bool,
    start: usize,
    found: Option<(usize, usize, Vec<Option<Range<usize>>>)>,
}

/// Look at every way to match from every start. The steps are those of all of them.
pub fn longest(
    re: &Regex,
    text: &[u8],
    offset: usize,
    steps: usize,
    regions: &Cell<(usize, usize)>,
) -> Result<Option<Captures>> {
    let mut state = State::new(re, text, offset, steps, (true, true), regions);
    state.longest.on = true;
    let mut stack = Stack::default();
    let mut start = offset;
    while start <= text.len() {
        let long = |found: &(usize, usize, _)| found.1 - found.0;
        let known = state.longest.found.as_ref().map(long);
        // No later match can be longer.
        if known.is_some_and(|known| known >= text.len() - start) {
            break;
        }
        let next = start + state.after(start).map_or(1, Unit::width);
        if let (Some(starts), Some(b)) = (&re.starts, text.get(start)) {
            if !starts[usize::from(*b)] {
                state.tick()?;
                start = next;
                continue;
            }
        }
        state.slots.clear();
        state.slots.resize(re.groups + 1, None);
        state.undo.clear();
        state.longest.start = start;
        stack.push(Task::End);
        if re.not_empty == Empty::Anywhere || re.not_empty == Empty::AtStart && start == offset {
            stack.push(Task::Not(start, re.not_empty));
        }
        start = match state.run(Task::Branch(&re.branches, 0), start, &mut stack)? {
            Err(Stop::Commit) => break,
            Err(Stop::Skip(pos)) => next.max(pos),
            _ => next,
        };
    }
    Ok(state.longest.found.take().map(|(start, end, mut slots)| {
        let start = slots[0].as_ref().map_or(start, |r| r.start);
        slots[0] = Some(start..end);
        slots
    }))
}
impl State<'_> {
    /// Keep a match if it is longer than the others. Whether the search can end here.
    pub(super) fn ended(&mut self, end: usize) -> bool {
        if !self.longest.on {
            return true;
        }
        let start = self.longest.start;
        let known = self.longest.found.as_ref().map(|(start, end, _)| end - start);
        if known.is_none_or(|known| end - start > known) {
            self.longest.found = Some((start, end, self.slots.clone()));
        }
        end == self.text.len()
    }
}
