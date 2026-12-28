//! less(1) --mouse. What a terminal reports of its mouse, in the SGR form and in
//! the older one (XTerm Control Sequences, Mouse Tracking).

#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    Up,
    Down,
    /// A button went down or up in a row, counted from 0.
    Press(u8, usize),
    Release(u8, usize),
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
        [b'M', button, _, row] => {
            let button = button.wrapping_sub(32);
            let row = usize::from(row.wrapping_sub(33));
            Some(event(button.into(), row, button & 3 != 3))
        }
        [b'<', fields @ .., end @ (b'M' | b'm')] => {
            let text = std::str::from_utf8(fields).ok()?;
            let mut numbers = text.split(';').map(str::parse::<usize>);
            let (Some(Ok(button)), Some(Ok(_)), Some(Ok(row))) =
                (numbers.next(), numbers.next(), numbers.next())
            else {
                return None;
            };
            Some(event(button, row.saturating_sub(1), *end == b'M'))
        }
        _ => None,
    }
}

fn event(button: usize, row: usize, down: bool) -> Event {
    match (button, down) {
        (64, _) => Event::Up,
        (65, _) => Event::Down,
        (0..=2, true) => Event::Press(button as u8, row),
        (0..=2, false) => Event::Release(button as u8, row),
        (3, false) => Event::Release(0, row),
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
        assert_eq!(report(b"\x1b[<2;3;4m"), Some(Event::Release(2, 3)));
        assert_eq!(report(b"\x1b[M\x60!!"), Some(Event::Up));
        assert_eq!(report(b"\x1b[M !$"), Some(Event::Press(0, 3)));
        assert_eq!(report(b"\x1b[I"), None);
        assert_eq!(report(b"\x1b[<1;M"), None);
    }
}
