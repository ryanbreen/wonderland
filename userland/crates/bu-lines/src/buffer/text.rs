//! The text of a line. Those of a file that was read share its bytes, which takes much less
//! memory than bytes of its own for each line, and less time.
use std::{borrow::Borrow, fmt, ops::Deref, rc::Rc};

#[derive(Clone, Default)]
pub struct Text {
    whole: Rc<Vec<u8>>,
    at: usize,
    len: usize,
}

impl Text {
    /// The lines of a text, whose bytes they keep.
    pub(crate) fn lines(data: Vec<u8>) -> impl Iterator<Item = Self> {
        let mut ends = usize::from(!data.is_empty() && !data.ends_with(b"\n"));
        let whole = Rc::new(data);
        let mut at = 0;
        std::iter::from_fn(move || {
            let len = match bu_bytes::find_byte(&whole[at..], b'\n') {
                Some(len) => len,
                None if ends > 0 => {
                    ends = 0;
                    whole.len() - at
                }
                None => return None,
            };
            let line = Self {
                whole: whole.clone(),
                at,
                len,
            };
            at = (at + len + 1).min(whole.len());
            Some(line)
        })
    }
    /// Whether two are the same bytes in memory, which says so of a long text in no time.
    pub fn is(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.whole, &other.whole) && (self.at, self.len) == (other.at, other.len)
    }
}

impl Deref for Text {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        &self.whole[self.at..self.at + self.len]
    }
}
impl AsRef<[u8]> for Text {
    fn as_ref(&self) -> &[u8] {
        self
    }
}
impl Borrow<[u8]> for Text {
    fn borrow(&self) -> &[u8] {
        self
    }
}
impl From<Vec<u8>> for Text {
    fn from(bytes: Vec<u8>) -> Self {
        let len = bytes.len();
        Self {
            whole: Rc::new(bytes),
            at: 0,
            len,
        }
    }
}
impl From<&[u8]> for Text {
    fn from(bytes: &[u8]) -> Self {
        bytes.to_vec().into()
    }
}
impl PartialEq for Text {
    fn eq(&self, other: &Self) -> bool {
        self.is(other) || **self == **other
    }
}
impl Eq for Text {}
impl fmt::Debug for Text {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        (**self).fmt(f)
    }
}
