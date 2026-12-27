//! The body of a request, or of the answer of another server.
use crate::request::Length;

/// Follows a body to its end.
#[derive(Default)]
pub struct Intake {
    state: State,
    /// The bytes that came, with those that frame the chunks.
    pub size: u64,
}
#[derive(Clone, Copy, Default, PartialEq)]
enum State {
    #[default]
    Done,
    Plain(u64),
    /// The digits of the size of a chunk: how many of them are here, and what they say.
    Size(u8, u64),
    /// The rest of the line, with that size.
    Extension(u64),
    Chunk(u64),
    /// The line end behind a chunk.
    End,
    /// A line behind the last chunk, and how many of its bytes are here.
    Trailer(u16),
    Endless,
}

impl Intake {
    pub fn new(length: Length) -> Self {
        let state = match length {
            Length::Nothing | Length::Bytes(0) => State::Done,
            Length::Bytes(count) => State::Plain(count),
            Length::Chunked => State::Size(0, 0),
        };
        Self { state, size: 0 }
    }
    /// For what follows a request that does not hold.
    pub fn endless() -> Self {
        Self {
            state: State::Endless,
            size: 0,
        }
    }
    pub fn is_done(&self) -> bool {
        self.state == State::Done
    }
    /// Whether there is a body, and nothing of it came.
    pub fn is_awaited(&self) -> bool {
        self.size == 0 && !matches!(self.state, State::Done | State::Endless)
    }

    /// How many bytes of the body follow at once, if nothing frames them.
    pub fn left(&self) -> Option<u64> {
        match self.state {
            State::Plain(left) => Some(left),
            State::Endless => Some(u64::MAX),
            _ => None,
        }
    }
    /// Count so many of those bytes, which somebody else took.
    pub fn skip(&mut self, count: u64) {
        self.size += count;
        if let State::Plain(left) = self.state {
            self.state = match left - count {
                0 => State::Done,
                left => State::Plain(left),
            };
        }
    }
    /// Take the bytes of the body away from the input.
    pub fn take(&mut self, input: &mut Vec<u8>) -> Result<(), ()> {
        self.pass(input, None)
    }
    /// The same, with a place for what is in the chunks: RFC 9112 section 7.1.
    pub fn pass(&mut self, input: &mut Vec<u8>, mut out: Option<&mut Vec<u8>>) -> Result<(), ()> {
        let mut at = 0;
        while at < input.len() && self.state != State::Done {
            let rest = &input[at..];
            let skip = |left: u64| usize::try_from(left).unwrap_or(usize::MAX).min(rest.len());
            let byte = rest[0];
            let mut count = 1;
            let is_data = matches!(
                self.state,
                State::Endless | State::Plain(_) | State::Chunk(_)
            );
            self.state = match self.state {
                State::Done => State::Done,
                State::Endless => {
                    count = rest.len();
                    State::Endless
                }
                State::Plain(left) => {
                    count = skip(left);
                    match left - count as u64 {
                        0 => State::Done,
                        left => State::Plain(left),
                    }
                }
                State::Size(digits, size) => match (byte as char).to_digit(16) {
                    Some(digit) if digits < 15 => {
                        State::Size(digits + 1, size << 4 | u64::from(digit))
                    }
                    None if digits > 0 && b"\r\n; \t".contains(&byte) => {
                        count = 0;
                        State::Extension(size)
                    }
                    _ => return Err(()),
                },
                State::Extension(size) => match byte {
                    b'\n' if size == 0 => State::Trailer(0),
                    b'\n' => State::Chunk(size),
                    _ => State::Extension(size),
                },
                State::Chunk(left) => {
                    count = skip(left);
                    match left - count as u64 {
                        0 => State::End,
                        left => State::Chunk(left),
                    }
                }
                State::End => match byte {
                    b'\r' => State::End,
                    b'\n' => State::Size(0, 0),
                    _ => return Err(()),
                },
                State::Trailer(length) => match byte {
                    b'\n' if length == 0 => State::Done,
                    b'\n' => State::Trailer(0),
                    b'\r' => State::Trailer(length),
                    _ => State::Trailer(length.checked_add(1).ok_or(())?),
                },
            };
            if let Some(out) = out.as_mut().filter(|_| is_data) {
                out.extend(&rest[..count]);
            }
            at += count;
            self.size += count as u64;
        }
        input.drain(..at);
        Ok(())
    }
}

#[test]
fn bodies_and_what_follows() {
    let chunks = b"4;a=b\r\n0\r\n\r\r\n1A\r\nabcdefghijklmnopqrstuvwxyz\r\n0\r\nA: b\r\n\r\nGET";
    // Whole, and one byte after the other.
    for step in [chunks.len(), 1] {
        let mut intake = Intake::new(Length::Chunked);
        let (mut input, mut out) = (Vec::new(), Vec::new());
        for part in chunks.chunks(step) {
            input.extend(part);
            intake.pass(&mut input, Some(&mut out)).unwrap();
        }
        assert_eq!(out, b"0\r\n\rabcdefghijklmnopqrstuvwxyz");
        assert_eq!((intake.is_done(), &input[..]), (true, &b"GET"[..]));
        assert_eq!(intake.size, chunks.len() as u64 - 3);
    }
    for bad in ["x\r\n", "\r\n", "1\r\nab", "1234567890123456\r\n", "-1\r\n"] {
        let mut intake = Intake::new(Length::Chunked);
        assert!(intake.take(&mut bad.into()).is_err(), "{bad}");
    }
    let mut intake = Intake::new(Length::Bytes(3));
    let mut input = b"ab".to_vec();
    intake.take(&mut input).unwrap();
    assert!(!intake.is_done() && input.is_empty());
    input.extend(b"cd");
    intake.take(&mut input).unwrap();
    assert!(intake.is_done() && input == b"d");
}
