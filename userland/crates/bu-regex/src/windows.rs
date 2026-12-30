//! A few characters side by side that every match has to have, each from a range such as
//! the digits. Where a pattern has no rare text, few lines hold such a window, and a scan
//! for one passes the others as fast as a scan for a text does.
use super::{needles::share, prefix::chunk, Class, Inst, Item, Prog, Unit};

/// Starts looked at together.
const WIDE: usize = 64;
/// The most characters of a window.
const MOST: usize = 4;

pub(super) struct Window {
    /// The first byte of each range, and how far the last one is from it.
    ranges: [(u8, u8); MOST],
    count: usize,
    /// How often it may turn up in a million bytes.
    pub(super) cost: u32,
}

/// The ASCII characters that INST takes, if it takes no others and is no line's end.
fn range(p: &Prog, inst: Inst) -> Option<u128> {
    // Letters have cases outside ASCII. A closed set has them in it.
    let cased = p.icase && !(p.closed && matches!(inst, Inst::Bracket(_)));
    let plain = |lo: char, hi: char| {
        let letters = cased && (lo..=hi).any(|c| c.is_ascii_alphabetic());
        hi.is_ascii() && !letters
    };
    let ascii = match inst {
        Inst::Rune(Unit::Scalar(c)) => plain(c, c),
        Inst::Bracket(i) => {
            let set = &p.brackets[i as usize];
            let item = |item: &Item| match *item {
                Item::Scalar(c) => plain(c, c),
                Item::Range(lo, hi) => plain(lo, hi),
                Item::Class(Class::Digit) => true,
                _ => false,
            };
            !set.negate && set.items.iter().all(item)
        }
        _ => false,
    };
    let taken = super::scanner::ascii(p, inst);
    (ascii && taken != 0 && taken >> b'\n' & 1 == 0).then_some(taken)
}

impl Window {
    /// The window that is likely to be the rarest. None if there is none.
    pub(super) fn new(p: &Prog) -> Option<Self> {
        let count = p.insts.len();
        if count > 1000 {
            return None;
        }
        let consumes = |inst: Inst| {
            use Inst::{Assert, Backref, Jmp, Match, Reset, Save, Split};
            !matches!(
                inst,
                Split(..) | Jmp(_) | Save(_) | Reset(_) | Assert(_) | Backref(_) | Match
            )
        };
        // The instructions that a character can come from just before each one. The
        // number past the last stands for the start of the match.
        let mut before = vec![Vec::new(); count];
        let mut seen = vec![usize::MAX; count];
        let starts = (0..count)
            .filter(|&pc| consumes(p.insts[pc]))
            .chain([count]);
        for from in starts {
            let mut stack = vec![if from == count { 0 } else { from + 1 }];
            while let Some(pc) = stack.pop() {
                if std::mem::replace(&mut seen[pc], from) == from {
                    continue;
                }
                match p.insts[pc] {
                    Inst::Split(a, b) => stack.extend([a as usize, b as usize]),
                    Inst::Jmp(a) => stack.push(a as usize),
                    Inst::Save(_) | Inst::Reset(_) | Inst::Assert(_) => stack.push(pc + 1),
                    // It can take nothing.
                    Inst::Backref(_) => return None,
                    Inst::Match => {}
                    _ => before[pc].push(from),
                }
            }
        }
        let mut best: Option<Self> = None;
        let mut over = 0;
        let mut passed = vec![0i32; count + 1];
        for (pc, &inst) in p.insts.iter().enumerate() {
            let targets = match inst {
                Inst::Split(a, b) => [a, b],
                Inst::Jmp(a) => [a, a],
                _ => continue,
            };
            for to in targets
                .map(|to| to as usize)
                .into_iter()
                .filter(|&to| to > pc + 1)
            {
                passed[pc + 1] += 1;
                passed[to] -= 1;
            }
        }
        for (pc, change) in passed.iter().enumerate().take(count) {
            over += change;
            // An instruction that no jump passes over is on every path.
            if over > 0 || !consumes(p.insts[pc]) {
                continue;
            }
            // From the last character back.
            let mut ranges = Vec::new();
            let mut last = vec![pc];
            while ranges.len() < MOST && !last.contains(&count) {
                let mut set = last.iter().map(|&pc| range(p, p.insts[pc]));
                let set = set.try_fold(0, |all, one| Some(all | one?));
                let Some(set) = set else {
                    break;
                };
                // What is between them and in no set lets a few more lines through.
                ranges.push(set.trailing_zeros() as u8..=127 - set.leading_zeros() as u8);
                last = last
                    .iter()
                    .flat_map(|&pc| before[pc].iter().copied())
                    .collect();
                last.sort_unstable();
                last.dedup();
            }
            if ranges.len() < 2 {
                continue;
            }
            ranges.reverse();
            // That is a text.
            if ranges.iter().all(|range| range.start() == range.end()) {
                continue;
            }
            // One digit is likely to stand beside another, so the rarest two count.
            let mut shares: Vec<u32> = ranges.iter().map(|r| r.clone().map(share).sum()).collect();
            shares.sort_unstable();
            let cost = shares[0] * shares[1];
            let count = ranges.len();
            let rare = (cost, MOST - count);
            if best
                .as_ref()
                .is_none_or(|best| rare < (best.cost, MOST - best.count))
            {
                let ends = ranges.iter().map(|r| (*r.start(), r.end() - r.start()));
                let mut ranges = [(0, u8::MAX); MOST];
                ranges.iter_mut().zip(ends).for_each(|(to, one)| *to = one);
                best = Some(Self {
                    ranges,
                    count,
                    cost,
                });
            }
        }
        best
    }

    /// A place in the first window of TEXT at FROM or later.
    pub(super) fn find(&self, text: &[u8], from: usize) -> Option<usize> {
        match self.count {
            2 => self.search::<2>(text, from),
            3 => self.search::<3>(text, from),
            _ => self.search::<4>(text, from),
        }
    }
    fn search<const N: usize>(&self, text: &[u8], from: usize) -> Option<usize> {
        let ranges: &[(u8, u8); N] = self.ranges.first_chunk()?;
        let mut at = from;
        while let Some(block) = text[at..].get(..WIDE + N - 1) {
            let mut all = [u8::MAX; WIDE];
            for (i, &(low, over)) in ranges.iter().enumerate() {
                for (all, &b) in all.iter_mut().zip(&block[i..i + WIDE]) {
                    *all &= if b.wrapping_sub(low) <= over {
                        u8::MAX
                    } else {
                        0
                    };
                }
            }
            if all.iter().fold(0, |any, b| any | b) != 0 {
                let mut eights = (0..WIDE).step_by(8).map(|i| (i, chunk(&all, i)));
                let (i, hits) = eights.find(|(_, hits)| *hits != 0)?;
                return Some(at + i + hits.trailing_zeros() as usize / 8);
            }
            at += WIDE;
        }
        let fits = |window: &[u8]| {
            let mut pairs = window.iter().zip(ranges);
            pairs.all(|(b, &(low, over))| b.wrapping_sub(low) <= over)
        };
        text[at..].windows(N).position(fits).map(|i| at + i)
    }
}

#[test]
fn every_match_has_the_window() {
    let window = |pattern: &str, icase| {
        let options = super::Options {
            icase,
            ..Default::default()
        };
        let re = super::Regex::new(pattern, options).unwrap();
        let window = Window::new(&re.0);
        (re, window)
    };
    for (pattern, icase, expected) in [
        ("[0-9]{3}-[0-9]{4}", false, "0-9 0-9 0-9 -"),
        ("[0-9]+[.][0-9]+", false, "0-9 . 0-9"),
        ("[[:digit:]]{2}:", true, "0-9 0-9 :"),
        ("[A-Z][A-Z]?[0-9]", false, "A-Z 0-9"),
        ("(a|b)c", false, "a-b c"),
        ("(a|b)c", true, ""),
        ("[0-9a-f]:", false, "0-f :"),
        ("(ab)?c", false, ""),
        ("[0-9][^x]", false, ""),
        ("([0-9]-)*[0-9]", false, ""),
        ("([0-9]-)+", false, "0-9 -"),
        ("[0-9]é", false, ""),
        (r"[0-9]\b-", false, "0-9 -"),
    ] {
        let (_, found) = window(pattern, icase);
        let found = found.map_or(String::new(), |w| {
            let name = |&(low, over): &(u8, u8)| match over {
                0 => char::from(low).to_string(),
                _ => format!("{}-{}", char::from(low), char::from(low + over)),
            };
            w.ranges[..w.count]
                .iter()
                .map(name)
                .collect::<Vec<_>>()
                .join(" ")
        });
        assert_eq!(found, expected, "{pattern}");
    }
    let mut x = 1u64;
    let patterns = [
        "[0-9]{2}-[0-9]",
        "([0-9]|a-)+-1",
        "[0-9][0-9]+(x|[a-c]-)[0-9]?",
        "[ab][0-9]+$",
    ];
    for pattern in patterns {
        let (re, window) = window(pattern, false);
        let window = window.unwrap();
        for _ in 0..2000 {
            x = x.wrapping_mul(6364136223846793005).wrapping_add(1);
            let pad = (x >> 40) as usize % 100;
            let mut text = vec![b' '; pad];
            text.extend((0..12).map(|i| b"0179-ab-cx  "[(x >> (20 + 3 * i)) as usize % 12]));
            text.resize(text.len() + (x >> 50) as usize % 90, b' ');
            if let Some(found) = re.find_bytes(&text).unwrap() {
                let place = window.find(&text, 0);
                assert!(place.is_some_and(|place| place < found.end), "{pattern}");
            }
        }
    }
}
