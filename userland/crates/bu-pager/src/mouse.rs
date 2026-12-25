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

/// The bytes of a report behind `ESC [`.
#[derive(Default)]
pub struct Report(Vec<u8>);
impl Report {
    /// Take a byte in, and tell what happened when the report is whole. The
    /// error is for bytes that are no report.
    pub fn push(&mut self, byte: u8) -> Result<Option<Event>, ()> {
        self.0.push(byte);
        match self.0.as_slice() {
            [b'M'] | [b'M', _] | [b'M', _, _] | [b'<'] => Ok(None),
            [b'M', button, _, row] => {
                let button = button.wrapping_sub(32);
                let row = usize::from(row.wrapping_sub(33));
                Ok(Some(event(button.into(), row, button & 3 != 3)))
            }
            [b'<', .., b'0'..=b'9' | b';'] if self.0.len() < 24 => Ok(None),
            [b'<', fields @ .., end @ (b'M' | b'm')] => {
                let text = std::str::from_utf8(fields).map_err(|_| ())?;
                let mut numbers = text.split(';').map(str::parse::<usize>);
                let (Some(Ok(button)), Some(Ok(_)), Some(Ok(row))) =
                    (numbers.next(), numbers.next(), numbers.next())
                else {
                    return Err(());
                };
                Ok(Some(event(button, row.saturating_sub(1), *end == b'M')))
            }
            _ => Err(()),
        }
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

    fn read(bytes: &[u8]) -> Result<Option<Event>, ()> {
        let mut report = Report::default();
        let (last, first) = bytes.split_last().unwrap();
        for &b in first {
            assert_eq!(report.push(b), Ok(None));
        }
        report.push(*last)
    }

    #[test]
    fn both_forms() {
        assert_eq!(read(b"<65;3;4M"), Ok(Some(Event::Down)));
        assert_eq!(read(b"<0;3;4M"), Ok(Some(Event::Press(0, 3))));
        assert_eq!(read(b"<2;3;4m"), Ok(Some(Event::Release(2, 3))));
        assert_eq!(read(b"M\x60!!"), Ok(Some(Event::Up)));
        assert_eq!(read(b"M !$"), Ok(Some(Event::Press(0, 3))));
        assert_eq!(read(b"A"), Err(()));
        assert_eq!(read(b"<1;M"), Err(()));
    }
}
