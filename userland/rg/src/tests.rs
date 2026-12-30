//! Every fast way of a search gives what a look at one line after the other gives.
use super::{
    matcher::{Finder, Plan},
    options::{Binary, Case, Options},
};
use std::ops::Range;

struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1);
        (self.0 >> 33) as usize % sides
    }

    fn one(&mut self, times: usize) -> bool {
        self.roll(times) == 0
    }

    fn of<'a, T: ?Sized>(&mut self, all: &[&'a T]) -> &'a T {
        all[self.roll(all.len())]
    }
}

const WORDS: [&str; 16] = [
    "hit", "HIT", "a", "b", "ab", "k", "K", "\u{212a}", "é", "É", "ß", "s", "ſ", "x1", "_", "-",
];
const PIECES: [&str; 40] = [
    ".", "^", "$", "\\b", "\\B", "\\w", "\\W", "\\s", "\\S", "\\d", "[^a]", "[^acegikmo]", "[a-f]",
    "[^x\\n]", "(?i:hit)", "(?i:k)", "(?-u:.)", "(?-u:\\W)", "(?-u:[^acegikmo])", "(?s:.)", "é?",
    "a*", "[ab]+", "(a|b)", "(?:hit|x)", "\\pL", "\\A", "\\z", "\\t", "[\\s--\\r]", "(?m:^)",
    "(?-m:$)", "(?i-u:K)", "\\x{e9}", "(?U:a+)", "[[:space:]]", " ", ":", "\\b{start}", "\\b{end}",
];
const TEXTS: [&[u8]; 26] = [
    b"hit", b"HIT", b"Hit", b"a", b"b", b"ab", b"k", b"K", "\u{212a}".as_bytes(), "é".as_bytes(),
    "É".as_bytes(), "ß".as_bytes(), "ſ".as_bytes(), b"S", b"x1", b"_", b"-", b" ", b"\t", b"\r",
    b"\xff", b"\xc3", b"\xa9", b"0", b":", b"",
];

fn pattern(dice: &mut Dice, plain: bool) -> String {
    let mut out = String::new();
    for _ in 0..=dice.roll(3) {
        out += match plain || dice.one(3) {
            true => dice.of(&WORDS),
            false => dice.of(&PIECES),
        };
    }
    out
}

/// The matches in LINE, one after the other.
fn hits(finder: &Finder, line: &[u8]) -> Vec<Range<usize>> {
    let mut all: Vec<Range<usize>> = Vec::new();
    let mut from = 0;
    while let Some((hit, _)) = finder.next(line, from, all.last().map(|hit| hit.end), false).unwrap() {
        from = hit.end;
        all.push(hit);
    }
    all
}

#[test]
fn every_way_finds_the_same() {
    let rounds = std::env::var("RG_ROUNDS").map_or(1_000, |rounds| rounds.parse().unwrap());
    let seed = std::env::var("RG_SEED").map_or(674, |seed| seed.parse().unwrap());
    let mut dice = Dice(seed);
    let (mut cases, mut found) = (0, 0);
    for _ in 0..rounds {
        let mut o = Options::default();
        o.fixed = dice.one(4);
        o.case = [Case::Minded, Case::Ignored, Case::Smart][dice.roll(3)];
        o.word = dice.one(4);
        o.line = dice.one(4);
        o.unicode = !dice.one(4);
        o.crlf = dice.one(3);
        o.null_data = !o.crlf && dice.one(4);
        o.binary = Binary::Text;
        let plain = o.fixed || dice.one(2);
        let many = [1, 2, 13, 20][dice.roll(4)];
        let patterns: Vec<String> = (0..many).map(|_| pattern(&mut dice, plain)).collect();
        // One pattern alone is never looked for as a set of texts.
        let one = |p: &String| match o.fixed {
            true => format!("(?:{})", bu_pattern::escape(p)),
            false => format!("(?:{p})"),
        };
        let joined = patterns.iter().map(one).collect::<Vec<_>>().join("|");
        let mut slow = o.clone();
        slow.fixed = false;
        let (fast, slow) = (Plan::new(&patterns, &o), Plan::new(&[joined], &slow));
        let say = format!(
            "{patterns:?} {:?} F{} w{} x{} u{} crlf{} null{}",
            o.case, o.fixed, o.word, o.line, o.unicode, o.crlf, o.null_data
        );
        let (Ok((_, fast)), Ok((_, slow))) = (&fast, &slow) else {
            assert_eq!(fast.is_ok(), slow.is_ok(), "{say}");
            continue;
        };
        // What needs no text also matches behind a CR, and the line is then one with a match.
        let empty = o.word && slow.find(b"", 0).unwrap().is_some();
        let behind = o.crlf && (empty || patterns.iter().any(|p| p.contains("\\B")));
        let end = if o.null_data { 0 } else { b'\n' };
        for _ in 0..10 {
            let mut block = Vec::new();
            let mut lines = Vec::new();
            for _ in 0..=dice.roll(5) {
                let start = block.len();
                for _ in 0..dice.roll(5) {
                    block.extend_from_slice(dice.of(&TEXTS));
                    if o.null_data && dice.one(6) {
                        block.push(b'\n');
                    }
                }
                if o.crlf && !dice.one(4) {
                    block.push(b'\r');
                }
                lines.push(start..block.len());
                block.push(end);
            }
            let say = format!("{say} in {}", block.escape_ascii());
            let wanted: Vec<_> = lines
                .iter()
                .filter(|line| slow.find(&block[(*line).clone()], 0).unwrap().is_some())
                .cloned()
                .collect();
            let mut got = Vec::new();
            let mut at = 0;
            while let Some(line) = fast.line(&block, at).unwrap() {
                at = line.end + 1;
                got.push(line);
            }
            if behind {
                assert!(wanted.iter().all(|line| got.contains(line)), "{say}");
            } else {
                assert_eq!(got, wanted, "{say}");
            }
            if let Some(count) = fast.count(&block).unwrap() {
                assert_eq!(count, got.len(), "{say}");
            }
            for line in lines {
                let line = &block[line];
                assert_eq!(hits(fast, line), hits(slow, line), "{say}");
            }
            cases += 1;
            found += usize::from(!wanted.is_empty());
        }
    }
    assert!(found * 5 > cases && cases > rounds * 4, "{found} of {cases}");
}
