//! Patterns that never have to go back: what follows a repeated character
//! cannot be that character, so there is one way at most to match from a place.
use super::{
    class::{high, Fold, High, Part, Set},
    Atom, Branches, Piece,
};
use bu_bytes::Charset;

pub enum Step {
    /// A character of a set, from so many times to so many times.
    Char(Set, usize, usize),
    /// As few as the steps after it can go on with.
    Lazy(Set, usize, usize),
    /// Characters that have to be before or after this place, or must not.
    Beside(Beside),
    /// An atom that matches at once, one time.
    Atom(Atom),
    Open(usize),
    Close(usize),
}

pub struct Beside {
    pub behind: bool,
    pub positive: bool,
    pub branches: Vec<Vec<Set>>,
}

pub struct Straight {
    pub steps: Vec<Step>,
    /// Whether no match can start inside the first run of characters after one that
    /// started with the run failed.
    pub jump: bool,
    /// Whether the first reference is to the first run of characters, which is all of its group.
    pub echo: bool,
    /// The bytes that can be before a match, if one has to be there.
    pub before: Option<Box<[bool; 256]>>,
    /// What every match starts with, if that is more than one byte.
    pub text: Option<Text>,
}

/// A text to look for by its rarest byte.
pub struct Text {
    bytes: Vec<u8>,
    rare: usize,
    /// How many characters it has.
    pub chars: usize,
}
impl Text {
    /// The text that STEPS start with.
    fn new(steps: &[Step], charset: Charset) -> Option<Self> {
        let mut bytes = Vec::new();
        let mut chars = 0;
        for step in steps {
            let Step::Char(set, 1, 1) = step else { break };
            let ([Part::Literal(c)], false, Fold::None) = (&set.parts[..], set.inverted, set.fold)
            else {
                break;
            };
            chars += 1;
            match charset {
                Charset::Bytes => bytes.push(*c as u8),
                Charset::Utf8 => bytes.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes()),
            }
        }
        // The most common ones in texts at large, and in names.
        let common = b" etaoinsrhldcumfpgwybvk0123456789";
        let rank = |b: &u8| common.iter().position(|c| c == b).unwrap_or(common.len());
        let rare = (0..bytes.len()).max_by_key(|&i| rank(&bytes[i]))?;
        (bytes.len() > 1).then_some(Self { bytes, rare, chars })
    }
    /// The first place of it at FROM or later.
    pub fn find(&self, text: &[u8], from: usize) -> Option<usize> {
        let mut at = from + self.rare;
        loop {
            at += bu_bytes::find_byte(text.get(at..)?, self.bytes[self.rare])?;
            let start = at - self.rare;
            if text[start..].starts_with(&self.bytes) {
                return Some(start);
            }
            at += 1;
        }
    }
}

/// The most steps for a pattern whose groups are written out.
const LONGEST: usize = 200;

fn disjoint(a: &Set, b: &Set, charset: Charset) -> bool {
    let both = |c: char| a.matches(c) && b.matches(c);
    if charset == Charset::Bytes {
        return !(0..=u8::MAX).any(|c| both(char::from(c)));
    }
    !(0..0x80).any(|c| both(char::from(c)))
        && match (high(a), high(b)) {
            (High::None, _) | (_, High::None) => true,
            (High::These(these), _) | (_, High::These(these)) => !these.into_iter().any(both),
            _ => false,
        }
}

fn within(a: &Set, b: &Set, charset: Charset) -> bool {
    let bytes = charset == Charset::Bytes;
    let end = if bytes { 0xff } else { 0x7f };
    (bytes || matches!(high(a), High::None))
        && (0..=end)
            .map(char::from)
            .all(|c| !a.matches(c) || b.matches(c))
}

impl Straight {
    pub fn new(branches: &Branches, charset: Charset) -> Option<Self> {
        let [pieces] = &branches[..] else { return None };
        let mut steps = Vec::new();
        add(pieces, &mut steps)?;
        for (i, step) in steps.iter().enumerate() {
            let Step::Char(set, min, max) = step else {
                continue;
            };
            if min != max && !settled(set, *min, &steps[i + 1..], charset) {
                return None;
            }
        }
        // More than one would have to go over all their pairs of places.
        if steps.iter().filter(|s| matches!(s, Step::Lazy(..))).count() > 1 {
            return None;
        }
        let first = steps.iter().find(|step| !matches!(step, Step::Open(_)));
        let jump = matches!(first, Some(Step::Char(_, 1.., usize::MAX)))
            && !steps.iter().any(|s| matches!(s, Step::Atom(Atom::Ref(..))));
        let before = first.and_then(before);
        let text = Text::new(&steps, charset);
        Some(Self {
            text,
            echo: echo(&steps),
            steps,
            jump,
            before,
        })
    }
}

fn echo(steps: &[Step]) -> bool {
    let open = steps.iter().take_while(|step| matches!(step, Step::Open(_)));
    let rest = &steps[open.count()..];
    let [Step::Char(_, 1.., usize::MAX), rest @ ..] = rest else {
        return false;
    };
    let whole: Vec<usize> = rest
        .iter()
        .map_while(|step| match step {
            Step::Close(id) => Some(*id),
            _ => None,
        })
        .collect();
    let first = rest.iter().find_map(|step| match step {
        Step::Atom(Atom::Ref(ids, fold)) => Some((ids, fold)),
        _ => None,
    });
    let lazy = rest.iter().any(|step| matches!(step, Step::Lazy(..)));
    matches!(first, Some((ids, Fold::None)) if matches!(&ids[..], [id] if whole.contains(id))) && !lazy
}

/// The bytes that can be before a match whose first step is STEP, if one has to be there.
fn before(step: &Step) -> Option<Box<[bool; 256]>> {
    let Step::Beside(side) = step else {
        return None;
    };
    if !side.behind || !side.positive {
        return None;
    }
    let last: Vec<&Set> = side
        .branches
        .iter()
        .map(|b| b.last())
        .collect::<Option<_>>()?;
    let mut bytes = Box::new([false; 256]);
    for b in 0..=u8::MAX {
        bytes[usize::from(b)] = !b.is_ascii() || last.iter().any(|set| set.has_ascii(b));
    }
    Some(bytes)
}

fn add(pieces: &[Piece], steps: &mut Vec<Step>) -> Option<()> {
    for piece in pieces {
        let once = (piece.min, piece.max) == (1, 1);
        match &piece.atom {
            Atom::Char(set) if !piece.lazy || piece.min == piece.max => {
                steps.push(Step::Char(set.clone(), piece.min, piece.max))
            }
            Atom::Char(set) => steps.push(Step::Lazy(set.clone(), piece.min, piece.max)),
            Atom::Look(look) if once => steps.push(Step::Beside(Beside {
                behind: look.behind.is_some(),
                positive: look.positive,
                branches: look
                    .branches
                    .iter()
                    .map(|branch| sets(branch))
                    .collect::<Option<_>>()?,
            })),
            Atom::Group(branches, id) if piece.min == piece.max && branches.len() == 1 => {
                for _ in 0..piece.max.min(LONGEST) {
                    let before = steps.len();
                    steps.extend(id.map(Step::Open));
                    add(&branches[0], steps)?;
                    steps.extend(id.map(Step::Close));
                    if steps.len() == before {
                        // Nothing stays nothing, however often it is repeated.
                        break;
                    }
                    if steps.len() > LONGEST {
                        return None;
                    }
                }
                if piece.max > LONGEST {
                    return None;
                }
            }
            Atom::Anchor(kind, lines) if once => {
                steps.push(Step::Atom(Atom::Anchor(*kind, *lines)))
            }
            Atom::Edge(edge, set) if once => steps.push(Step::Atom(Atom::Edge(*edge, set.clone()))),
            Atom::Reset if once => steps.push(Step::Atom(Atom::Reset)),
            Atom::Ref(ids, fold) if once => {
                // A group that is open has nothing of its own yet.
                let open = |id: &usize| {
                    let last = steps.iter().rev().find_map(|step| match step {
                        Step::Open(n) if n == id => Some(true),
                        Step::Close(n) if n == id => Some(false),
                        _ => None,
                    });
                    last == Some(true)
                };
                if ids.iter().any(open) {
                    return None;
                }
                steps.push(Step::Atom(Atom::Ref(ids.clone(), *fold)))
            }
            _ => return None,
        }
    }
    Some(())
}

/// The characters of a branch that is one text of a fixed length.
fn sets(pieces: &[Piece]) -> Option<Vec<Set>> {
    let mut sets = Vec::new();
    for piece in pieces {
        match &piece.atom {
            Atom::Char(set) if piece.min == piece.max && piece.max <= LONGEST => {
                sets.extend(std::iter::repeat_n(set, piece.max).cloned())
            }
            _ => return None,
        }
    }
    (sets.len() <= LONGEST).then_some(sets)
}

/// Whether no shorter run of SET can go on with the steps AFTER it if the longest cannot.
fn settled(set: &Set, min: usize, after: &[Step], charset: Charset) -> bool {
    for step in after {
        match step {
            Step::Open(_) | Step::Close(_) | Step::Atom(Atom::Reset) => {}
            Step::Char(next, min, _) | Step::Lazy(next, min, _) => {
                if !disjoint(set, next, charset) {
                    return false;
                }
                if *min > 0 {
                    return true;
                }
            }
            Step::Beside(side) => {
                let mut branches = side.branches.iter();
                return !side.behind
                    && if side.positive {
                        branches.all(|sets| sets.first().is_some_and(|s| disjoint(set, s, charset)))
                    } else {
                        branches.any(|sets| matches!(&sets[..], [s] if within(set, s, charset)))
                    };
            }
            // A shorter run ends before one more of its characters.
            Step::Atom(Atom::Anchor('z' | '$', false)) => return true,
            // And after one, if it has any, so that no word starts there.
            Step::Atom(Atom::Edge(true, word)) => return min > 0 && within(set, word, charset),
            Step::Atom(_) => return false,
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use crate::Regex;
    use bu_bytes::Charset;

    /// Both ways to search find the same places, and the outline has every line.
    #[test]
    fn a_straight_search_finds_the_same() {
        let texts = [
            "aab=12b, é1=x:\"q\" \"\" ſk=77",
            "=ab=ab ab 11 122 é éé= \"a\"b\"",
            "",
            "aaaa",
            "user=u12 time=305ms",
        ];
        for pattern in [
            r"\w+=\w+",
            r"\w*=",
            r"\w??\w",
            r"\w+\b",
            r"\d{1,3}\b",
            r"(\d)\1",
            r"(\w+)=\1",
            r"((\w+)) \2",
            r"(\w+) \1=",
            r"(\w+) (?i:\1)=",
            r"\w+\K=",
            r#"".*?""#,
            r#""[^"]*""#,
            r"a.*?b",
            r"\d+(?=ms)",
            r"\d+(?!\d)",
            r"(?<=user=|e=)\w+",
            r"(?<!\w)a+$",
            r"(?<=[=é])\w+",
            r"(?<=|=)\w",
            r"[^é]+é",
            r"a*[bé]",
            r"ab=\K\d",
            r"ab ab",
            r"é1=x",
            r"aab*",
        ] {
            for charset in [Charset::Utf8, Charset::Bytes] {
                let quick = Regex::in_charset(pattern.as_bytes(), charset).unwrap();
                let mut slow = Regex::in_charset(pattern.as_bytes(), charset).unwrap();
                assert!(slow.straight.take().is_some(), "{pattern}");
                for text in texts.map(str::as_bytes) {
                    for from in (0..=text.len()).filter(|&i| charset.is_boundary(text, i)) {
                        assert_eq!(
                            quick.captures_at_bytes(text, from),
                            slow.captures_at_bytes(text, from),
                            "{pattern} {from}"
                        );
                    }
                }
            }
        }
        // Repeats of nothing take no time.
        let nothing = format!("{}{}", "(?:".repeat(9), "){200}".repeat(9));
        assert!(Regex::new(&nothing).unwrap().straight.is_some());
        // A shorter run could go on.
        for pattern in [
            r"\w+a",
            r"\d+\B",
            r"\d+(?!m)",
            r"\w+(?<=a)",
            r"é\w?\b[^a]",
            "(a|b)c",
        ] {
            assert!(Regex::new(pattern).unwrap().straight.is_none(), "{pattern}");
        }
    }
}
