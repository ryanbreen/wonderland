//! The types of RFC 4251 section 5.
use super::{Error, Result};

/// Reads the fields of a message, one after the other.
#[derive(Clone, Copy)]
pub struct Fields<'a>(pub &'a [u8]);
impl<'a> Fields<'a> {
    pub fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let (part, rest) = self.0.split_at_checked(n).ok_or(Error::SHORT)?;
        self.0 = rest;
        Ok(part)
    }
    pub fn byte(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    pub fn flag(&mut self) -> Result<bool> {
        Ok(self.byte()? != 0)
    }
    pub fn number(&mut self) -> Result<u32> {
        let bytes = self.take(4)?;
        Ok(bytes.iter().fold(0, |n, b| n << 8 | u32::from(*b)))
    }
    pub fn long(&mut self) -> Result<u64> {
        Ok(u64::from(self.number()?) << 32 | u64::from(self.number()?))
    }
    pub fn string(&mut self) -> Result<&'a [u8]> {
        let size = self.number()?;
        self.take(size as usize)
    }
    /// The digits of a number that is not negative, without zeros in front.
    pub fn integer(&mut self) -> Result<&'a [u8]> {
        let bytes = self.string()?;
        match bytes {
            [first, ..] if *first > 127 => Err(Error::Wrong("a negative number")),
            _ => Ok(bare(bytes)),
        }
    }
}
/// The names of a list.
pub fn names(list: &[u8]) -> impl Iterator<Item = &[u8]> {
    list.split(|b| *b == b',').filter(|name| !name.is_empty())
}
/// A number without the zeros in front.
pub fn bare(bytes: &[u8]) -> &[u8] {
    let zeros = bytes.iter().take_while(|b| **b == 0).count();
    &bytes[zeros..]
}

/// Adds the fields of a message.
pub trait Put {
    fn number(&mut self, n: u32);
    fn long(&mut self, n: u64);
    fn string(&mut self, bytes: &[u8]);
    /// A number that is not negative, from its digits.
    fn integer(&mut self, digits: &[u8]);
}
impl Put for Vec<u8> {
    fn number(&mut self, n: u32) {
        self.extend(n.to_be_bytes());
    }
    fn long(&mut self, n: u64) {
        self.extend(n.to_be_bytes());
    }
    fn string(&mut self, bytes: &[u8]) {
        self.number(bytes.len() as u32);
        self.extend(bytes);
    }
    fn integer(&mut self, digits: &[u8]) {
        let digits = bare(digits);
        let sign = digits.first().is_some_and(|first| *first > 127);
        self.number((digits.len() + usize::from(sign)) as u32);
        self.extend(sign.then_some(0));
        self.extend(digits);
    }
}

/// The examples of the section.
#[test]
fn numbers_of_rfc_4251() {
    for (digits, want) in [
        (&[][..], &[0, 0, 0, 0][..]),
        (
            &[0, 0x09, 0xa3, 0x78, 0xf9, 0xb2, 0xe3, 0x32, 0xa7],
            &[0, 0, 0, 8, 0x09, 0xa3, 0x78, 0xf9, 0xb2, 0xe3, 0x32, 0xa7],
        ),
        (&[0x80], &[0, 0, 0, 2, 0, 0x80]),
    ] {
        let mut out = Vec::new();
        out.integer(digits);
        assert_eq!(out, want);
        assert_eq!(Fields(&out).integer().unwrap(), bare(digits));
    }
    // -1234 is no size, and nothing is read past the end.
    assert!(Fields(&[0, 0, 0, 2, 0xed, 0xcc]).integer().is_err());
    assert!(Fields(&[0, 0, 0, 2, 1]).string().is_err());
}
