//! less(1) --mouse. What a terminal reports of its mouse, in the SGR form and in
//! the older one (XTerm Control Sequences, Mouse Tracking).

#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    Up,
    Down,
    /// A button went down in a row, counted from 0.
    Press(u8, usize),
    /// A button went up in a row and a column.
    Release(u8, usize, usize),
    /// Something that less does nothing with.
    Other,
}

impl Event {
    /// The wheel scrolls also without --mouse, where a program that ran before left the
    /// reports on.
    pub fn is_wheel(&self) -> bool {
        matches!(self, Event::Up | Event::Down)
    }
}

/// What a whole sequence of the terminal says, if it is a report.
pub fn report(bytes: &[u8]) -> Option<Event> {
    match bytes.strip_prefix(b"\x1b[")? {
        [b'M', button, column, row] => {
            let button = button.wrapping_sub(32);
            let row = usize::from(row.wrapping_sub(33));
            let column = usize::from(column.wrapping_sub(33));
            Some(event(button.into(), (row, column), button & 3 != 3))
        }
        [b'<', fields @ .., end @ (b'M' | b'm')] => {
            let text = std::str::from_utf8(fields).ok()?;
            let mut numbers = text.split(';').map(str::parse::<usize>);
            let (Some(Ok(button)), Some(Ok(column)), Some(Ok(row))) =
                (numbers.next(), numbers.next(), numbers.next())
            else {
                return None;
            };
            let place = (row.saturating_sub(1), column.saturating_sub(1));
            Some(event(button, place, *end == b'M'))
        }
        _ => None,
    }
}

fn event(button: usize, (row, column): (usize, usize), down: bool) -> Event {
    match (button, down) {
        (64, _) => Event::Up,
        (65, _) => Event::Down,
        (0..=2, true) => Event::Press(button as u8, row),
        (0..=2, false) => Event::Release(button as u8, row, column),
        (3, false) => Event::Release(0, row, column),
        _ => Event::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_forms() {
        assert_eq!(report(b"\x1b[<65;3;4M"), Some(Event::Down));
        assert_eq!(report(b"\x1b[<0;3;4M"), Some(Event::Press(0, 3)));
        assert_eq!(report(b"\x1b[<2;3;4m"), Some(Event::Release(2, 3, 2)));
        assert_eq!(report(b"\x1b[M\x60!!"), Some(Event::Up));
        assert_eq!(report(b"\x1b[M !$"), Some(Event::Press(0, 3)));
        assert_eq!(report(b"\x1b[I"), None);
        assert_eq!(report(b"\x1b[<1;M"), None);
    }
}
