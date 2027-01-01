//! The places of the characters in the sequence of a locale, by which the C
//! library of Linux decides what is in a range such as `[a-z]`. It is another one
//! than the order of text: all small letters of a script come before its capital
//! ones there, each with its accents.

use std::sync::Arc;

/// A table of three levels over the numbers of the characters. The first two hold
/// offsets in bytes, where zero stands for a part without values.
pub struct Places {
    words: Vec<u32>,
    weights: Option<Box<dyn Main>>,
}

/// What orders characters first in a text: a letter, whatever its case and its accents.
pub trait Main: Send + Sync {
    /// Nothing for a character that the locale does not have, or ignores at first.
    fn weight(&self, c: char) -> Option<&[u8]>;
}

/// Where a program gets the places of its locale when a pattern has a range.
/// There are none where the numbers of the characters decide.
pub type OfLocale = fn() -> Option<Arc<Places>>;

/// The shift and the size of the first level, the shift and the mask of the
/// second one, and the mask of the third one.
const HEAD: usize = 5;
/// The place of a character that the locale does not have.
const NONE: u32 = u32::MAX;

impl Places {
    /// The words of the table as a compiled LC_COLLATE has them.
    pub fn new(words: Vec<u32>) -> Option<Self> {
        let &[first, _, second, middle, low, ..] = &words[..] else {
            return None;
        };
        // The bits of a number are for one level each, and no table has others.
        let is_known = second < first && first < 21;
        let is_known =
            is_known && low == (1 << second) - 1 && middle == (1 << (first - second)) - 1;
        is_known.then_some(Self { words, weights: None })
    }

    /// The same, with what equivalence classes such as `[[=a=]]` go by.
    pub fn with_weights(self, weights: Box<dyn Main>) -> Self {
        Self { weights: Some(weights), ..self }
    }

    /// Whether two characters are of one equivalence class.
    pub fn is_same(&self, a: char, b: char) -> bool {
        let weights = self.weights.as_deref();
        let weight = |c| weights.and_then(|weights| weights.weight(c));
        a == b || weight(a).is_some_and(|a| weight(b) == Some(a))
    }

    /// The characters of an equivalence class, as runs of their numbers in order.
    pub fn same(&self, c: char) -> Vec<(char, char)> {
        let weights = self.weights.as_deref();
        let Some((weights, own)) = weights.and_then(|all| Some((all, all.weight(c)?))) else {
            return vec![(c, c)];
        };
        let mut runs: Vec<(char, char)> = Vec::new();
        for (first, last) in self.between(0, NONE) {
            for c in (first..=last).filter(|c| weights.weight(*c) == Some(own)) {
                match runs.last_mut() {
                    Some((_, end)) if u32::from(*end) + 1 == u32::from(c) => *end = c,
                    _ => runs.push((c, c)),
                }
            }
        }
        runs
    }

    fn word(&self, offset: u32, index: u32) -> Option<u32> {
        let at = (offset / 4).checked_add(index)?;
        self.words.get(at as usize).copied()
    }

    /// The place of a character, or nothing if the locale does not have it.
    pub fn place(&self, c: char) -> Option<u32> {
        let c = u32::from(c);
        let high = c >> self.words[0];
        if high >= self.words[1] {
            return None;
        }
        let mut offset = self.word(4 * HEAD as u32, high)?;
        for index in [c >> self.words[2] & self.words[3], c & self.words[4]] {
            if offset == 0 {
                return None;
            }
            offset = self.word(offset, index)?;
        }
        (offset != NONE).then_some(offset)
    }

    /// The characters from one place to another one, as runs of their numbers in
    /// order.
    pub fn between(&self, first: u32, last: u32) -> Vec<(char, char)> {
        let mut runs: Vec<(char, char)> = Vec::new();
        let block = 1 << self.words[2];
        for start in (0..=u32::from(char::MAX)).step_by(block) {
            let high = start >> self.words[0];
            if high >= self.words[1] {
                break;
            }
            let middle = self.word(4 * HEAD as u32, high).filter(|&at| at != 0);
            let middle =
                middle.and_then(|at| self.word(at, start >> self.words[2] & self.words[3]));
            let Some(low) = middle.filter(|&at| at != 0) else {
                continue;
            };
            let places = self.words.get(low as usize / 4..).unwrap_or(&[]);
            for (c, place) in (start..).zip(&places[..places.len().min(block)]) {
                if !(first..=last).contains(place) || *place == NONE {
                    continue;
                }
                let Some(c) = char::from_u32(c) else { continue };
                match runs.last_mut() {
                    Some((_, end)) if u32::from(*end) + 1 == u32::from(c) => *end = c,
                    _ => runs.push((c, c)),
                }
            }
        }
        runs
    }
}

/// The letter b between a and c, and c before both, as no table needs to be in the
/// order of the numbers.
#[test]
fn a_range_goes_by_the_places() {
    // One word in the first level, 16 in the second one, and 64 in the third one.
    let mut words = vec![10, 1, 6, 15, 63, 24];
    words.extend([0; 16]);
    words[6 + 1] = 88;
    words.extend([NONE; 64]);
    let mut put = |c: char, place| words[22 + (c as usize & 63)] = place;
    for (place, c) in ['c', 'a', 'b', 'x'].into_iter().enumerate() {
        put(c, place as u32);
    }
    let places = Places::new(words.clone()).unwrap();
    assert_eq!(
        ['c', 'x', 'y', '1', 'é', '一'].map(|c| places.place(c)),
        [Some(0), Some(3), None, None, None, None]
    );
    assert_eq!(places.between(1, 3), [('a', 'b'), ('x', 'x')]);
    assert_eq!(places.between(0, 1), [('a', 'a'), ('c', 'c')]);
    // Damage gives other places, and ends no program.
    for at in 0..words.len() {
        for value in [0, 1, 0xffff_fff0] {
            let mut words = words.clone();
            words[at] = value;
            if let Some(places) = Places::new(words) {
                places.between(0, NONE);
                let _ = ['a', char::MAX].map(|c| places.place(c));
            }
        }
    }
    assert!(Places::new(Vec::new()).is_none());
}
