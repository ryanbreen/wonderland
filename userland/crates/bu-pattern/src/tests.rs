use super::*;
use bu_bytes::Unit;

/// A search that tries every way in its order.
struct Slow<'a> {
    text: &'a [u8],
    charset: Charset,
    icase: bool,
    lines: bool,
    unicode_words: bool,
    steps: std::cell::Cell<usize>,
}
const MOST: usize = 100_000;
type Slots = Vec<Option<Range<usize>>>;

impl Slow<'_> {
    fn unit(&self, at: usize) -> Option<(char, usize)> {
        let unit = self.charset.units(&self.text[at..]).next()?;
        let c = match unit {
            Unit::Scalar(c) => Some(c),
            Unit::Invalid(b) if self.charset == Charset::Bytes => Some(b.into()),
            Unit::Invalid(_) => None,
        };
        c.map(|c| (c, unit.width()))
    }
    fn word(&self, unit: Option<Unit>) -> bool {
        let of = if self.unicode_words {
            sets::in_word
        } else {
            sets::in_ascii_word
        };
        unit.and_then(Unit::scalar).is_some_and(of)
    }
    fn holds(&self, assert: Assert, at: usize) -> bool {
        let before = self.charset.units(&self.text[..at]).next_back();
        let after = self.charset.units(&self.text[at..]).next();
        let (left, right) = (self.word(before), self.word(after));
        let feed = |unit| self.lines && unit == Some(Unit::Scalar('\n'));
        match assert {
            Assert::LineStart => before.is_none() || feed(before),
            Assert::LineEnd => after.is_none() || feed(after),
            Assert::TextStart => before.is_none(),
            Assert::TextEnd => after.is_none(),
            Assert::WordBoundary => left != right,
            Assert::NotWordBoundary => left == right,
            Assert::WordStart => !left && right,
            Assert::WordEnd => left && !right,
            Assert::AfterNonWord => !left,
            Assert::BeforeNonWord => !right,
        }
    }
    fn go(
        &self,
        tree: &Tree,
        at: usize,
        slots: &mut Slots,
        rest: &mut dyn FnMut(usize, &mut Slots) -> bool,
    ) -> bool {
        self.steps.set(self.steps.get() + 1);
        // The answer does not count then.
        if self.steps.get() > MOST {
            return true;
        }
        match tree {
            Tree::Empty => rest(at, slots),
            Tree::Char(own) => match self.unit(at) {
                Some((c, width)) if c == *own || self.icase && others(c).any(|c| c == *own) => {
                    rest(at + width, slots)
                }
                _ => false,
            },
            Tree::Set(runs) => match self.unit(at) {
                Some((c, width)) if sets::has(runs, c) => rest(at + width, slots),
                _ => false,
            },
            Tree::Assert(assert) => self.holds(*assert, at) && rest(at, slots),
            Tree::Group(number, tree) => {
                let number = *number as usize;
                let old = slots[number].clone();
                let found = self.go(tree, at, slots, &mut |end, slots| {
                    let last = slots[number].replace(at..end);
                    let found = rest(end, slots);
                    if !found {
                        slots[number] = last;
                    }
                    found
                });
                if !found {
                    slots[number] = old;
                }
                found
            }
            Tree::Concat(trees) => match trees.split_first() {
                None => rest(at, slots),
                Some((first, others)) => {
                    let others = Tree::Concat(others.to_vec());
                    self.go(first, at, slots, &mut |at, slots| {
                        self.go(&others, at, slots, rest)
                    })
                }
            },
            Tree::Alternate(trees) => trees.iter().any(|tree| self.go(tree, at, slots, rest)),
            Tree::Repeat {
                tree,
                min,
                max,
                greedy,
            } => self.repeat(tree, ((*min, *max, *greedy), true), at, slots, rest),
        }
    }
    fn repeat(
        &self,
        tree: &Tree,
        ((min, max, greedy), first): ((u32, Option<u32>, bool), bool),
        at: usize,
        slots: &mut Slots,
        rest: &mut dyn FnMut(usize, &mut Slots) -> bool,
    ) -> bool {
        if min == 0 && max == Some(0) {
            return rest(at, slots);
        }
        let less = max.map(|max| max - 1);
        let round = |slots: &mut Slots, rest: &mut dyn FnMut(usize, &mut Slots) -> bool| {
            self.go(tree, at, slots, &mut |end, slots| {
                // A round without text is the first and the last, or not one at all.
                if end == at && min <= 1 && max.is_none() {
                    return (first || min == 1) && rest(end, slots);
                }
                let bounds = (min.saturating_sub(1), less, greedy);
                self.repeat(tree, (bounds, false), end, slots, rest)
            })
        };
        if min > 0 {
            return round(slots, rest);
        }
        match greedy {
            true => round(slots, rest) || rest(at, slots),
            false => rest(at, slots) || round(slots, rest),
        }
    }
    fn find(&self, tree: &Tree, groups: usize, from: usize) -> Option<Slots> {
        let mut at = from;
        loop {
            let mut slots = vec![None; groups + 1];
            let mut end = None;
            let found = self.go(tree, at, &mut slots, &mut |to, _| {
                end = Some(to);
                true
            });
            if found {
                slots[0] = Some(at..end?);
                return Some(slots);
            }
            at += self.charset.units(&self.text[at..]).next()?.width();
        }
    }
}

/// Whether a round without text can be one of many. Which one it then is, only a comparison
/// with the original tells.
fn odd(tree: &Tree) -> bool {
    match tree {
        Tree::Group(_, tree) => odd(tree),
        Tree::Concat(trees) | Tree::Alternate(trees) => trees.iter().any(odd),
        Tree::Repeat { tree, max, .. } => max.is_none() && tree.can_be_empty() || odd(tree),
        _ => false,
    }
}

struct Dice(u64);
impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1);
        (self.0 >> 33) as usize % sides
    }
}

fn pattern(dice: &mut Dice, depth: usize, bytes: bool) -> String {
    let pieces = [
        "a", "b", "ab", ".", "[ab]", "[^a]", "\\w", "\\W", "\\b", "\\B", "^", "$", "é", "É", "k",
        "\\d", "\\s", "[a-é]", "\\pL", "x", "\\<", "\\>", "\\b{start-half}", "\\b{end-half}", "\n",
        "(?i:k)", "(?i:É)", "[\\w--a]", "(?s:.)", "\\A", "\\z", "abc", "foo",
    ];
    let raw = ["(?-u:.)", "(?-u:\\xc3)", "(?-u:[^a])", "a", "é", "[é-ë]", ".", "k"];
    let mut out = String::new();
    for _ in 0..=dice.roll(3) {
        let piece = match dice.roll(5) {
            0 | 1 if depth > 0 => {
                let open = ["(", "(?:", "(?i:", "(?U:"][dice.roll(4)];
                let mut inner = pattern(dice, depth - 1, bytes);
                while dice.roll(3) == 0 {
                    inner = format!("{inner}|{}", pattern(dice, depth - 1, bytes));
                }
                format!("{open}{inner})")
            }
            _ if bytes => raw[dice.roll(raw.len())].into(),
            _ => pieces[dice.roll(pieces.len())].into(),
        };
        out += &piece;
        if dice.roll(3) == 0 {
            let repeats = ["*", "+", "?", "*?", "+?", "??", "{2}", "{1,2}", "{0,2}?", "{2,}"];
            out += repeats[dice.roll(repeats.len())];
        }
    }
    out
}

#[test]
fn every_search_agrees_with_the_slow_one() {
    let mut dice = Dice(7);
    let (mut found, mut mixed) = (0, 0);
    let pieces: [&[u8]; 14] = [
        b"a", b"b", b"ab", "é".as_bytes(), "É".as_bytes(), b"k", "\u{212a}".as_bytes(), b" ", b"1",
        b"\n", b"\xff", b"\xc3", b"foo", b"A",
    ];
    for round in 0..15_000 {
        let bytes = round % 8 == 0;
        let text_of = pattern(&mut dice, 2, bytes);
        let lines = round % 3 == 0;
        let flags = Flags {
            icase: round % 5 == 0,
            lines: true,
            ..Default::default()
        };
        let Ok(parsed) = Parsed::new(&text_of, flags) else {
            mixed += 1;
            continue;
        };
        if odd(&parsed.tree) {
            mixed += 1;
            continue;
        }
        let around = [Around::Nothing, Around::Words, Around::Lines][round / 7 % 3];
        let tree = match (around, lines) {
            (Around::Nothing, _) => parsed.tree.clone(),
            (Around::Words, _) => Tree::Concat(vec![
                Tree::Assert(Assert::AfterNonWord),
                parsed.tree.clone(),
                Tree::Assert(Assert::BeforeNonWord),
            ]),
            (Around::Lines, _) => Tree::Concat(vec![
                Tree::Assert(Assert::LineStart),
                parsed.tree.clone(),
                Tree::Assert(Assert::LineEnd),
            ]),
        };
        let (charset, icase) = (parsed.options.charset, parsed.options.cases.is_some());
        let unicode_words = parsed.options.words == UNICODE
            && !text_of.contains("(?-u");
        let groups = parsed.groups as usize;
        let matcher = parsed.compile(around, lines).unwrap();
        for _ in 0..4 {
            let mut text = Vec::new();
            for _ in 0..dice.roll(9) {
                let piece = pieces[dice.roll(pieces.len())];
                if lines || piece != b"\n" {
                    text.extend_from_slice(piece);
                }
            }
            let slow = Slow {
                text: &text,
                charset,
                icase,
                lines,
                unicode_words,
                steps: Default::default(),
            };
            let expected = slow.find(&tree, groups, 0);
            if slow.steps.get() > MOST {
                mixed += 1;
                continue;
            }
            let say = format!("{text_of:?} {around:?} {lines} {flags:?} in {}", text.escape_ascii());
            let span = matcher.union.find_at_bytes(&text, 0).unwrap();
            assert_eq!(span, expected.as_ref().and_then(|e| e[0].clone()), "{say}");
            let is = matcher.union.is_match_bytes(&text).unwrap();
            assert_eq!(is, expected.is_some(), "{say}");
            let all = matcher.union.captures_at_bytes(&text, 0).unwrap();
            assert_eq!(all, expected, "{say}");
            if let Some(span) = span.filter(|span| span.end > span.start) {
                let next = matcher.union.captures_at_bytes(&text, span.end);
                if charset.is_boundary(&text, span.end) {
                    assert_eq!(next.unwrap(), slow.find(&tree, groups, span.end), "{say}");
                }
            }
            if !lines {
                let mut block = b"zz\n\n".to_vec();
                block.extend_from_slice(&text);
                block.push(b'\n');
                let hits = [&b"zz"[..], b"", &text].into_iter().map(|line| {
                    let steps = Default::default();
                    let slow = Slow { text: line, steps, ..slow };
                    usize::from(slow.find(&tree, groups, 0).is_some())
                });
                let hits: usize = hits.sum();
                assert_eq!(matcher.union.count(&block).unwrap(), hits, "{say}");
            }
            found += usize::from(expected.is_some());
        }
    }
    assert!(found > 7_000 && mixed < 5_000, "{found} {mixed}");
}

#[test]
fn letters_beside_sets_have_all_cases() {
    for (pattern, text) in [
        (r"\W|a", "A"),
        (r"a|\W", "xA"),
        (r"[\x{100}-\x{200}]|a", "A"),
        (r"(?:[^a-zé]|a)b", "zAB"),
        (r"\p{Greek}|k", "\u{212a}"),
    ] {
        let flags = Flags {
            icase: true,
            ..Flags::default()
        };
        let parsed = Parsed::new(pattern, flags).unwrap();
        let say = format!("{pattern} {:?}", parsed.tree);
        let matcher = parsed.compile(Around::Nothing, false).unwrap();
        assert!(matcher.union.is_match_bytes(text.as_bytes()).unwrap(), "{say}");
    }
    // A search of many lines at once for the rarest part of a match sees them too.
    let flags = Flags {
        icase: true,
        ..Flags::default()
    };
    for text in ["1\u{212a}2", "1K2", "1k2"] {
        let parsed = Parsed::new("[0-9]k[0-9]", flags).unwrap();
        let matcher = parsed.compile(Around::Nothing, false).unwrap();
        let block = format!("{}{text}\n{}", "a line\n".repeat(99), "1 2\n".repeat(99));
        let line = matcher.union.line(block.as_bytes(), 0).unwrap();
        assert_eq!(line, Some(693..693 + text.len()), "{text}");
    }
}
