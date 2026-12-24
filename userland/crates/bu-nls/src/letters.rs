//! LC_CTYPE: what the bytes are that stand for a character alone. In a
//! character set of more bytes, such as UTF-8, those are the ones of ASCII.
use crate::format::File;
use crate::{values, Reader, Values, Variables};
use std::env;

#[derive(Clone, Debug, PartialEq)]
pub struct Letters {
    /// Each byte as a capital letter, or itself where it has none.
    pub upper: [u8; 256],
    /// Whether only the letters of ASCII have another one there.
    pub is_ascii: bool,
    /// Letters and digits.
    pub is_alnum: [bool; 256],
    pub is_print: [bool; 256],
}

/// The places of the classes, in the order that the file has them.
const PRINT: u32 = 6;
const ALNUM: u32 = 11;
/// The tables start with the bytes from 128 as negative numbers.
const NEGATIVE: usize = 128;

impl Default for Letters {
    /// Those of the C locale.
    fn default() -> Self {
        let bytes: [u8; 256] = std::array::from_fn(|b| b as u8);
        Self {
            upper: bytes.map(|b| b.to_ascii_uppercase()),
            is_ascii: true,
            is_alnum: bytes.map(|b| b.is_ascii_alphanumeric()),
            is_print: bytes.map(|b| matches!(b, b' '..=b'~')),
        }
    }
}

impl Letters {
    /// Those of the locale in the environment.
    pub fn current() -> Self {
        Self::of(&|key| env::var_os(key), Reader::Program)
    }

    /// Those of the locale in these variables.
    pub fn of(get: &Variables, reader: Reader) -> Self {
        match values(get, "LC_CTYPE", reader) {
            Some(Values::Compiled(file)) => Self::compiled(&file).unwrap_or_default(),
            _ => Self::default(),
        }
    }

    fn compiled(file: &File) -> Option<Self> {
        let classes = file.from(0).as_chunks::<2>().0.get(NEGATIVE..)?;
        let classes = classes.first_chunk::<256>()?;
        let is = |class: u32| classes.map(|bits| u16::from_be_bytes(bits) >> class & 1 != 0);
        let mut upper = [0; 256];
        for (b, upper) in upper.iter_mut().enumerate() {
            *upper = file.word_at(1, NEGATIVE + b)? as u8;
        }
        Some(Self {
            upper,
            is_ascii: upper == Self::default().upper,
            is_alnum: is(ALNUM),
            is_print: is(PRINT),
        })
    }
}
