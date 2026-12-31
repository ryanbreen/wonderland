//! The words after a port: pairs of a parameter and its value.
use bu_netcfg::{refuse, Result};
use std::io;

pub type Words<'a> = &'a [&'a [u8]];
fn text(word: &[u8]) -> String {
    String::from_utf8_lossy(word).into_owned()
}
/// What is said of an argument list that no option can take.
pub fn usage(why: &str) -> io::Error {
    let why = if why.is_empty() {
        String::new()
    } else {
        format!("{why}\n")
    };
    refuse(
        format!("ethtool: bad command line argument(s)\n{why}For more information run ethtool -h\n"),
        1,
    )
}
/// The same, after a line that says what is wrong.
pub fn usage_after(why: &str) -> io::Error {
    refuse(
        format!("{why}\nethtool: bad command line argument(s)\nFor more information run ethtool -h\n"),
        1,
    )
}
/// A number: decimal, or hexadecimal after 0x.
pub fn number(word: &[u8]) -> Option<u64> {
    let word = std::str::from_utf8(word).ok()?;
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_hexdigit());
    match word.strip_prefix("0x").or_else(|| word.strip_prefix("0X")) {
        Some(hex) => u64::from_str_radix(Some(hex).filter(|h| digits(h))?, 16).ok(),
        None => Some(word).filter(|w| digits(w))?.parse().ok(),
    }
}
/// A number of one, two, or four bytes.
pub fn number_to(word: &[u8], most: u32) -> Option<u32> {
    let n = number(word)?;
    u32::try_from(n).ok().filter(|n| *n <= most)
}
/// A number for the older calls: one that starts with 0 is octal.
pub fn older(word: &[u8]) -> Option<u64> {
    match word {
        [b'0', digits @ ..] if digits.first().is_some_and(u8::is_ascii_digit) => {
            u64::from_str_radix(std::str::from_utf8(digits).ok()?, 8).ok()
        }
        _ => number(word),
    }
}
pub fn older_to(word: &[u8], most: u32) -> Option<u32> {
    let n = older(word)?;
    u32::try_from(n).ok().filter(|n| *n <= most)
}
/// Hexadecimal digits, with or without 0x, as 32-bit words from the lowest.
pub fn hexadecimal(word: &[u8]) -> Option<Vec<u32>> {
    let digits = word.strip_prefix(b"0x").unwrap_or(word);
    if digits.is_empty() || digits.len() > 256 || !digits.iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    let words = digits.rchunks(8).map(|part| {
        let part = std::str::from_utf8(part).ok()?;
        u32::from_str_radix(part, 16).ok()
    });
    words.collect()
}
/// Bytes with colons between them.
pub fn octets(word: &[u8]) -> Option<Vec<u8>> {
    let part = |p: &[u8]| {
        if p.is_empty() || p.len() > 2 {
            return None;
        }
        u8::from_str_radix(std::str::from_utf8(p).ok()?, 16).ok()
    };
    word.split(|&b| b == b':').map(part).collect()
}
/// A reader of parameters, which words its refusals.
pub struct Reader<'a> {
    option: String,
    words: Words<'a>,
    seen: Vec<&'a [u8]>,
    pub name: &'a [u8],
}
impl<'a> Reader<'a> {
    pub fn new(option: &str, words: Words<'a>) -> Self {
        Self {
            option: option.into(),
            words,
            seen: vec![],
            name: b"",
        }
    }
    pub fn say(&self, why: impl std::fmt::Display) -> io::Error {
        refuse(format!("ethtool ({}): {why}\n", self.option), 1)
    }
    /// The next parameter. Each may stand once.
    pub fn next(&mut self) -> Result<Option<&'a [u8]>> {
        let Some((first, rest)) = self.words.split_first() else {
            return Ok(None);
        };
        self.words = rest;
        self.name = first;
        if self.seen.contains(first) {
            return Err(self.say(format!("duplicate parameter '{}'", text(first))));
        }
        self.seen.push(first);
        Ok(Some(first))
    }
    /// The next word, whatever it is.
    pub fn word(&mut self) -> Option<&'a [u8]> {
        let (first, rest) = self.words.split_first()?;
        self.words = rest;
        Some(first)
    }
    pub fn peek(&self) -> Option<&'a [u8]> {
        self.words.first().copied()
    }
    pub fn unknown(&self) -> io::Error {
        self.say(format!("unknown parameter '{}'", text(self.name)))
    }
    pub fn missing(&self) -> io::Error {
        self.say("parameters missing")
    }
    pub fn value(&mut self) -> Result<&'a [u8]> {
        match self.word() {
            Some(w) => Ok(w),
            None => Err(self.say(format!("no value for parameter '{}'", text(self.name)))),
        }
    }
    pub fn invalid(&self, value: &[u8]) -> io::Error {
        self.say(format!(
            "invalid value '{}' for parameter '{}'",
            text(value),
            text(self.name)
        ))
    }
    pub fn read<T>(&mut self, how: impl FnOnce(&[u8]) -> Option<T>) -> Result<T> {
        let word = self.value()?;
        how(word).ok_or_else(|| self.invalid(word))
    }
    pub fn u32(&mut self) -> Result<u32> {
        self.read(|w| number_to(w, u32::MAX))
    }
    pub fn u8(&mut self) -> Result<u8> {
        self.read(|w| number_to(w, 255).map(|n| n as u8))
    }
    pub fn on_off(&mut self) -> Result<bool> {
        self.read(|w| match w {
            b"on" => Some(true),
            b"off" => Some(false),
            _ => None,
        })
    }
    /// The number of one of these words.
    pub fn one_of<T: Copy>(&mut self, list: &[(&str, T)]) -> Result<T> {
        self.read(|w| Some(list.iter().find(|x| x.0.as_bytes() == w)?.1))
    }
    /// `NAME on|off`..., to the end or to `--`.
    pub fn switches(&mut self, parameter: &str) -> Result<Vec<(Vec<u8>, bool)>> {
        let mut list = vec![];
        while let Some(name) = self.word().filter(|w| *w != b"--") {
            let on = match self.word() {
                Some(b"on") => true,
                Some(b"off") => false,
                _ => {
                    let whose = match parameter {
                        "" => String::new(),
                        p => format!(" for parameter '{p}'"),
                    };
                    return Err(self.say(format!(
                        "flag '{}'{whose} is not followed by 'on' or 'off'",
                        text(name)
                    )));
                }
            };
            list.push((name.to_vec(), on))
        }
        Ok(list)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_and_masks() {
        assert_eq!(number(b"010"), Some(10));
        assert_eq!(number(b"0x10"), Some(16));
        for bad in [&b"-1"[..], b"+1", b"", b"0x", b"1x", b"0x+1"] {
            assert_eq!(number(bad), None);
        }
        assert_eq!(number_to(b"256", 255), None);
        assert_eq!(hexadecimal(b"0x100000000"), Some(vec![0, 1]));
        assert_eq!(hexadecimal(b"ff"), Some(vec![255]));
        assert_eq!(hexadecimal(b"1000baseT/Full"), None);
        assert_eq!(octets(b"1:2:ff"), Some(vec![1, 2, 255]));
        assert_eq!(octets(b"1:2:"), None);
    }
}
