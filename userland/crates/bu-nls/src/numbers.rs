//! LC_NUMERIC: the decimal point, and the marks between groups of digits.
use crate::{text, values, Reader, Text, Values, Variables};
use std::borrow::Cow;
use std::env;

#[derive(Clone, Debug, PartialEq)]
pub struct Numbers {
    pub point: Text,
    /// Nothing in a locale that does not group digits.
    pub separator: Text,
    /// The sizes of the groups from the right. The last one repeats, unless
    /// it is `NO_MORE`.
    grouping: Text,
}

/// What ends the groups: CHAR_MAX in localeconv(3).
const NO_MORE: u8 = 127;

/// The values of the C locale.
pub static C: Numbers = Numbers {
    point: text("."),
    separator: text(""),
    grouping: text(""),
};

impl Numbers {
    /// Those of the locale in the environment.
    pub fn current() -> Self {
        Self::of(&|key| env::var_os(key), Reader::Program)
    }

    /// Those of the locale in these variables.
    pub fn of(get: &Variables, reader: Reader) -> Self {
        let owned = |s: &[u8]| Text::from(s.to_vec());
        let numbers = match values(get, "LC_NUMERIC", reader) {
            Some(Values::Compiled(file)) => Self {
                point: owned(file.string(0)),
                separator: owned(file.string(1)),
                grouping: owned(file.string(2)),
            },
            Some(Values::Lines(data)) => {
                let mut lines = data.split(|&b| b == b'\n').map(owned);
                let mut next = || lines.next().unwrap_or_default();
                let (point, separator) = (next(), next());
                let size = |s: &[u8]| std::str::from_utf8(s).ok()?.trim().parse::<i8>().ok();
                let sizes = next();
                let sizes = sizes.split(|&b| b == b';').map_while(size);
                let sizes = sizes.map(|n| if n > 0 { n as u8 } else { NO_MORE });
                Self {
                    point,
                    separator,
                    grouping: sizes.collect::<Vec<u8>>().into(),
                }
            }
            None | Some(Values::Unordered(_)) => return C.clone(),
        };
        // A mark is one character, which has 16 bytes at most (MB_LEN_MAX).
        if numbers.point.is_empty() || numbers.point.len().max(numbers.separator.len()) > 16 {
            return C.clone();
        }
        numbers
    }

    /// Whether numbers look as they do in the C locale.
    pub fn is_plain(&self) -> bool {
        *self == C
    }

    /// How many marks a whole number with so many digits has.
    fn marks(&self, digits: usize) -> usize {
        self.sizes(digits).count().saturating_sub(1)
    }

    /// The groups of a number with so many digits, from the right.
    fn sizes(&self, digits: usize) -> impl Iterator<Item = usize> + '_ {
        let mut left = digits;
        let mut n = 0;
        std::iter::from_fn(move || {
            if left == 0 {
                return None;
            }
            let size = self.grouping.get(n).or(self.grouping.last()).copied();
            n += 1;
            let size = match size {
                _ if self.separator.is_empty() => left,
                None | Some(0 | NO_MORE..) => left,
                Some(size) => left.min(size.into()),
            };
            left -= size;
            Some(size)
        })
    }

    /// Put the marks between the digits of a whole number.
    pub fn group(&self, digits: &[u8]) -> Vec<u8> {
        let mut sizes: Vec<usize> = self.sizes(digits.len()).collect();
        let mut out = Vec::with_capacity(digits.len() + self.marks(digits.len()) * 4);
        let mut rest = digits;
        while let Some(size) = sizes.pop() {
            let (group, after) = rest.split_at(size);
            out.extend(group);
            if !after.is_empty() {
                out.extend(&self.separator[..]);
            }
            rest = after;
        }
        out
    }

    /// The mark between the whole part and the fraction, if it is another one
    /// than that of the C locale.
    fn point(&self) -> Option<&str> {
        let point = std::str::from_utf8(&self.point);
        point.ok().filter(|point| *point != ".")
    }

    /// Write a number of this locale as in the C locale. One that has the
    /// decimal point of the C locale stays as it is.
    pub fn plain<'a>(&self, number: &'a str) -> Cow<'a, str> {
        match self.point() {
            Some(point) if number.contains(point) && !number.contains('.') => {
                Cow::Owned(number.replacen(point, ".", 1))
            }
            _ => Cow::Borrowed(number),
        }
    }

    /// Let `read` read the number at the front, as if it had the decimal point
    /// of the C locale. It returns the length of the number too.
    pub fn read<T>(&self, text: &str, read: impl Fn(&str) -> (T, usize)) -> (T, usize) {
        let Some(point) = self.point() else {
            return read(text);
        };
        let at = text.find(point).unwrap_or(text.len());
        // The other point ends the number.
        if let Some(end) = text[..at].find('.') {
            return read(&text[..end]);
        }
        let Some(fraction) = text.get(at + point.len()..) else {
            return read(text);
        };
        let (value, length) = read(&[&text[..at], ".", fraction].concat());
        let more = if length > at { point.len() - 1 } else { 0 };
        (value, length + more)
    }

    /// Write a number that has the form of the C locale with the decimal
    /// point of this one, and its marks if `is_grouped`. What stands before
    /// and after the digits stays.
    pub fn localize<'a>(&self, number: &'a [u8], is_grouped: bool) -> Cow<'a, [u8]> {
        if self.is_plain() {
            return Cow::Borrowed(number);
        }
        let start = number.iter().position(u8::is_ascii_digit).unwrap_or(0);
        let digits = &number[start..];
        let end = digits
            .iter()
            .position(|b| !b.is_ascii_digit())
            .unwrap_or(digits.len());
        let (whole, rest) = digits.split_at(end);
        let mut out = number[..start].to_vec();
        if is_grouped {
            out.extend(self.group(whole));
        } else {
            out.extend(whole);
        }
        match rest.strip_prefix(b".") {
            Some(fraction) => {
                out.extend(&self.point[..]);
                out.extend(fraction);
            }
            None => out.extend(rest),
        }
        Cow::Owned(out)
    }

    /// The same without marks between the digits, for text that is UTF-8.
    pub fn text(&self, number: &str) -> String {
        String::from_utf8_lossy(&self.localize(number.as_bytes(), false)).into_owned()
    }
}
