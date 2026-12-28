//! What a client says about the order of answers (RFC 9218), in the field Priority of a request, or
//! in a frame that changes its mind.

/// The place of a request that says nothing, among those that take turns.
pub const SILENT: u8 = Priority {
    urgency: 3,
    is_incremental: true,
}
.rank();

/// How soon the client needs an answer, from 0 to 7, and whether a part of it is of use already.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Priority {
    pub urgency: u8,
    pub is_incremental: bool,
}
impl Default for Priority {
    /// What counts where only something else is said (section 4).
    fn default() -> Self {
        Self {
            urgency: 3,
            is_incremental: false,
        }
    }
}
impl Priority {
    /// The place among all others, from 1 on: the lowest one goes first. Answers of an even one
    /// take turns, and those of an odd one go out one after the other.
    pub const fn rank(self) -> u8 {
        1 + 2 * self.urgency + self.is_incremental as u8
    }
    /// Read a value, which is a dictionary (RFC 8941 section 3.2). One that is none says nothing.
    /// Names that are unknown, and values that make no sense for a known one, do not count.
    pub fn read(value: &[u8]) -> Option<Self> {
        let mut own = Self::default();
        let mut rest = value.trim_ascii();
        while !rest.is_empty() {
            let size =
                |one: &u8| matches!(one, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-' | b'.' | b'*');
            let count = rest.iter().take_while(|one| size(one)).count();
            let name = &rest[..count];
            if !matches!(name, [b'a'..=b'z' | b'*', ..]) {
                return None;
            }
            let end = end(&rest[count..])? + count;
            // Behind a value there can be parameters of its own.
            let said = rest[count..end].split(|one| *one == b';').next();
            let said = said.unwrap_or_default().trim_ascii_end();
            match (name, said) {
                (b"u", [b'=', digit @ b'0'..=b'7']) => own.urgency = digit - b'0',
                (b"i", b"" | b"=?1") => own.is_incremental = true,
                (b"i", b"=?0") => own.is_incremental = false,
                _ => (),
            }
            let Some(more) = rest[end..].strip_prefix(b",") else {
                break;
            };
            rest = more.trim_ascii_start();
            // A comma is only between two.
            if rest.is_empty() {
                return None;
            }
        }
        Some(own)
    }
}
/// Where a member of a dictionary ends, past the commas in its strings. None is a string without an
/// end.
fn end(text: &[u8]) -> Option<usize> {
    let (mut is_quoted, mut is_escaped) = (false, false);
    for (at, one) in text.iter().enumerate() {
        match one {
            _ if is_escaped => is_escaped = false,
            b'\\' if is_quoted => is_escaped = true,
            b'"' => is_quoted = !is_quoted,
            b',' if !is_quoted => return Some(at),
            _ => (),
        }
    }
    (!is_quoted).then_some(text.len())
}

#[test]
fn values_of_the_field() {
    let read = |text: &str| Priority::read(text.as_bytes()).map(Priority::rank);
    for (text, want) in [
        ("", Some(7)),
        ("u=0", Some(1)),
        ("u=5, i", Some(12)),
        ("i, u=1", Some(4)),
        ("i=?0,u=7;a=1", Some(15)),
        ("u=8", Some(7)),
        ("u=\"1\", i=1", Some(7)),
        ("u=1, u=2", Some(5)),
        ("x=\"a, u=1\", i", Some(8)),
        ("u=1,", None),
        ("U=1", None),
        ("x=\"", None),
    ] {
        assert_eq!(read(text), want, "{text}");
    }
    assert_eq!(SILENT, 8);
}
