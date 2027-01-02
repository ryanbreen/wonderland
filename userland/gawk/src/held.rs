//! The bytes that values share, with what is known of the characters in them.
use bu_bytes::{ByteSlice, Unit};
use std::{
    cell::Cell,
    ops::{Deref, DerefMut, Range},
};

/// A program that goes through a long text by substr() asks for one character
/// after another. So the buffer keeps where the last one was, and nothing is
/// counted from the start again.
#[derive(Clone, Debug, Default)]
pub(super) struct Held {
    bytes: Vec<u8>,
    seen: Cell<Seen>,
}

/// From this length on it is worth it.
pub(super) const LONG_TEXT: usize = 4096;

/// What is known of one text in the buffer.
#[derive(Clone, Copy, Debug, Default)]
struct Seen {
    from: usize,
    /// From there to here are ASCII characters only.
    ascii: usize,
    /// The character with this number, counted from 0, is at AT.
    number: usize,
    at: usize,
    /// The end of the text whose characters were counted, and their number.
    counted: (usize, usize),
    /// The end of the text that was found to be valid.
    valid: usize,
}

impl From<Vec<u8>> for Held {
    fn from(bytes: Vec<u8>) -> Self {
        Self {
            bytes,
            seen: Cell::default(),
        }
    }
}
impl Deref for Held {
    type Target = Vec<u8>;
    #[inline(always)]
    fn deref(&self) -> &Vec<u8> {
        &self.bytes
    }
}
impl DerefMut for Held {
    #[inline(always)]
    fn deref_mut(&mut self) -> &mut Vec<u8> {
        self.seen = Cell::default();
        &mut self.bytes
    }
}

/// The width of up to N characters, and how many there were.
fn walk(s: &[u8], n: usize) -> (usize, usize) {
    // Characters are never more than bytes, so this much is there if all are ASCII.
    let plain = &s[..n.min(s.len())];
    if plain.is_ascii() {
        return (plain.len(), plain.len());
    }
    let units = s.units().take(n).map(Unit::width);
    units.fold((0, 0), |(width, count), w| (width + w, count + 1))
}

impl Held {
    /// Add bytes at the end, where they change nothing of what is known.
    #[inline]
    pub(super) fn add(&mut self, more: &[u8]) {
        let Seen { from, ascii, .. } = self.seen.get();
        // The last character can have been cut in two.
        self.seen.set(Seen {
            from,
            ascii,
            number: ascii - from,
            at: ascii,
            counted: (0, 0),
            valid: 0,
        });
        self.bytes.extend_from_slice(more);
    }
    fn seen(&self, text: &Range<usize>) -> Seen {
        let seen = self.seen.get();
        if seen.from == text.start && seen.at >= text.start && seen.at.max(seen.ascii) <= text.end {
            return seen;
        }
        Seen {
            from: text.start,
            ascii: text.start,
            number: 0,
            at: text.start,
            counted: (0, 0),
            valid: 0,
        }
    }
    /// Where character NUMBER of TEXT is, or the end.
    fn find(&self, seen: &mut Seen, end: usize, number: usize) -> usize {
        let plain = seen.ascii - seen.from;
        if number <= plain {
            return seen.from + number;
        }
        let back = seen.number.saturating_sub(number);
        if back > 0 && back < number - plain && seen.valid == end {
            for _ in 0..back {
                let before = self.bytes[seen.ascii..seen.at].units().next_back();
                seen.at -= before.map_or(0, Unit::width);
            }
            seen.number = number;
            return seen.at;
        }
        if plain > seen.number || number < seen.number {
            // The nearest place that is known.
            (seen.number, seen.at) = (plain, seen.ascii);
        }
        let all_ascii = seen.at == seen.ascii;
        let rest = &self.bytes[seen.at..end];
        // A little more is looked at, so that the next few are known.
        let ahead = number - seen.number + 256;
        if all_ascii && rest[..ahead.min(rest.len())].is_ascii() {
            seen.ascii += ahead.min(rest.len());
            return (seen.from + number).min(end);
        }
        let (width, count) = walk(rest, number - seen.number);
        seen.at += width;
        seen.number += count;
        seen.at
    }
    /// The bytes of TAKE characters of TEXT after the first SKIP ones.
    pub(super) fn cut(&self, text: Range<usize>, skip: usize, take: usize) -> Range<usize> {
        let mut seen = self.seen(&text);
        // A position can be any number. None after the last byte is that of a character.
        let start = self.find(&mut seen, text.end, skip.min(text.len()));
        let end = if take >= text.end - start {
            text.end
        } else if start + take <= seen.ascii {
            start + take
        } else {
            start + walk(&self.bytes[start..text.end], take).0
        };
        self.seen.set(seen);
        start..end
    }
    /// Whether all characters of TEXT are valid.
    pub(super) fn is_valid(&self, text: Range<usize>) -> bool {
        let mut seen = self.seen(&text);
        if seen.valid != text.end && seen.ascii != text.end {
            let rest = &self.bytes[seen.ascii..text.end];
            if rest.is_ascii() {
                seen.ascii = text.end;
            } else if std::str::from_utf8(rest).is_err() {
                return false;
            }
            seen.valid = text.end;
            self.seen.set(seen);
        }
        true
    }
    /// The number of characters in TEXT.
    pub(super) fn count(&self, text: Range<usize>) -> usize {
        let mut seen = self.seen(&text);
        if seen.counted.0 == text.end {
            return seen.counted.1;
        }
        let rest = &self.bytes[seen.ascii..text.end];
        let plain = seen.ascii - seen.from;
        let count = if rest.is_ascii() {
            seen.ascii = text.end;
            text.len()
        } else {
            plain + walk(rest, usize::MAX).1
        };
        seen.counted = (text.end, count);
        self.seen.set(seen);
        count
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every cut and count is what a count from the start gives, in any order.
    #[test]
    fn cuts_are_those_of_a_count_from_the_start() {
        let texts = [
            "plain ".repeat(200).into_bytes(),
            "a\u{e9}\u{20ac}b".repeat(150).into_bytes(),
            [
                b"x".repeat(700),
                "\u{e9}".repeat(300).into_bytes(),
                b"\xff\xc3".to_vec(),
            ]
            .concat(),
        ];
        for text in texts {
            let held = Held::from([b"before ", &text[..], b" after"].concat());
            let range = 7..7 + text.len();
            assert_eq!(
                held.is_valid(range.clone()),
                std::str::from_utf8(&text).is_ok()
            );
            let units: Vec<usize> = text.units().map(Unit::width).collect();
            let at = |n: usize| 7 + units.iter().take(n).sum::<usize>();
            let mut number = 1;
            for round in 0..400 {
                number = match round % 5 {
                    0 | 1 => number + 1,
                    2 => number * 7 % (units.len() + 9),
                    3 => number.saturating_sub(2),
                    _ => number / 2,
                };
                let take = round % 30;
                let found = held.cut(range.clone(), number, take);
                assert_eq!(found, at(number)..at(number + take), "{number} {take}");
                if round % 50 == 0 {
                    assert_eq!(held.count(range.clone()), units.len());
                }
            }
        }
    }
}
