//! Patterns of ASCII text, `*`, and `?`, as most are. They match byte by byte
//! and need no other form.
use crate::expand::QUOTED;

pub struct Quick<'a> {
    pattern: &'a [u8],
    /// The marks of these bytes, or nothing if none is quoted.
    flags: &'a [u8],
    text: &'a [u8],
}

/// Which of the parts that match counts.
#[derive(Clone, Copy, PartialEq)]
enum Want {
    Whole,
    Shortest,
    Longest,
}

impl<'a> Quick<'a> {
    /// Nothing if the pattern has something else, or if `?` could stand for
    /// more than one byte of the text.
    pub fn new(pattern: &'a [u8], flags: &'a [u8], text: &'a [u8]) -> Option<Self> {
        let own = Self {
            pattern,
            flags,
            text,
        };
        let mut single = false;
        for (i, b) in pattern.iter().enumerate() {
            match b {
                b'[' | b'\\' | b'(' if !own.is_quoted(i) => return None,
                b'?' => single |= !own.is_quoted(i),
                0x80.. => return None,
                _ => {}
            }
        }
        (!single || text.is_ascii()).then_some(own)
    }

    fn is_quoted(&self, i: usize) -> bool {
        self.flags.get(i).is_some_and(|flags| flags & QUOTED != 0)
    }

    pub fn matches(&self) -> bool {
        self.end::<false>(Want::Whole).is_some()
    }

    /// The length of the shortest or longest part that matches at one end.
    pub fn part(&self, suffix: bool, longest: bool) -> Option<usize> {
        let want = if longest {
            Want::Longest
        } else {
            Want::Shortest
        };
        if suffix {
            self.end::<true>(want)
        } else {
            self.end::<false>(want)
        }
    }

    /// Whether the bytes of the pattern from `start` to `end`, which have no
    /// `*`, match the text at `at`. `BACK` counts both from their ends.
    fn fits<const BACK: bool>(&self, start: usize, end: usize, at: usize) -> bool {
        at + (end - start) <= self.text.len()
            && (start..end).all(|i| {
                let place = self.place::<BACK>(i);
                let j = at + i - start;
                let b = self.text[if BACK { self.text.len() - 1 - j } else { j }];
                self.pattern[place] == b || self.pattern[place] == b'?' && !self.is_quoted(place)
            })
    }

    fn place<const BACK: bool>(&self, i: usize) -> usize {
        if BACK {
            self.pattern.len() - 1 - i
        } else {
            i
        }
    }

    fn is_many<const BACK: bool>(&self, i: usize) -> bool {
        let place = self.place::<BACK>(i);
        self.pattern[place] == b'*' && !self.is_quoted(place)
    }

    /// Where the part ends. Between two `*`, the first place that fits leaves
    /// the most for the rest.
    fn end<const BACK: bool>(&self, want: Want) -> Option<usize> {
        let (count, len) = (self.pattern.len(), self.text.len());
        let piece = |start: usize| {
            let end = (start..count).find(|&i| self.is_many::<BACK>(i));
            end.unwrap_or(count)
        };
        let mut from = piece(0);
        if !self.fits::<BACK>(0, from, 0) {
            return None;
        }
        let mut at = from;
        if from == count {
            return (want != Want::Whole || at == len).then_some(at);
        }
        loop {
            while from < count && self.is_many::<BACK>(from) {
                from += 1;
            }
            if from == count {
                return Some(if want == Want::Shortest { at } else { len });
            }
            let end = piece(from);
            let width = end - from;
            let last = len.checked_sub(width)?;
            let mut places = at..=last;
            let fits = |place: &usize| self.fits::<BACK>(from, end, *place);
            let place = match want {
                Want::Whole if end == count => Some(last).filter(|last| *last >= at && fits(last)),
                Want::Longest if end == count => places.rev().find(fits),
                _ => places.find(fits),
            }?;
            at = place + width;
            if end == count {
                return Some(at);
            }
            from = end;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        expand::Text,
        pattern::{Pattern, Rules},
    };

    /// Every short pattern gives what the compiled form gives.
    #[test]
    fn agrees_with_the_compiled_pattern() {
        let words = |letters: &[u8], most: u32| {
            let mut words = vec![Vec::new()];
            for len in 1..=most {
                for n in 0..letters.len().pow(len) {
                    let letter = |i| letters[n / letters.len().pow(i) % letters.len()];
                    words.push((0..len).map(letter).collect::<Vec<u8>>());
                }
            }
            words
        };
        let texts = words(b"ab*", 5);
        for pattern in words(b"ab?*", 5) {
            let mut quoted = Text::default();
            for (i, b) in pattern.iter().enumerate() {
                quoted.add(&[*b], i % 3 == 1);
            }
            for own in [Text::pattern(&pattern), quoted] {
                let full = Pattern::compiled(&own, Rules::default());
                for text in &texts {
                    let quick = Quick::new(own.bytes(), own.flags(), text).expect("a quick one");
                    assert_eq!(quick.matches(), full.matches(text), "{pattern:?} {text:?}");
                    for (suffix, longest) in
                        [(false, false), (false, true), (true, false), (true, true)]
                    {
                        let len = quick.part(suffix, longest);
                        let part = full.part(text, suffix, longest);
                        assert_eq!(len, part, "{pattern:?} {text:?} {suffix} {longest}");
                    }
                }
            }
        }
    }
}
