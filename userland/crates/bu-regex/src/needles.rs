//! Texts of which every match has to contain one, for the search of many lines
//! at a time. Most lines hold none of them, and a scan for a few texts passes
//! those far faster than any automaton can.
use super::prefix::{chunk, splat, zeros};
use super::{Assert, Charset, Inst, Item, Prog, Unit};

/// Starts looked at together.
const WIDE: usize = 64;
/// The most texts to look for at once.
const MOST: usize = 12;
/// The longest text to look for.
const LONGEST: usize = 64;
/// The ASCII letters that a letter outside ASCII folds to, and that letter.
const ALIENS: [(u8, char); 3] = [(b'i', 'ı'), (b'k', '\u{212a}'), (b's', 'ſ')];

/// One byte of a text, at its distance from the start. With the bit of MASK
/// set, a letter has either case.
#[derive(Clone, Copy)]
struct Probe {
    at: usize,
    mask: u8,
    byte: u8,
}

struct Needle {
    bytes: Vec<u8>,
    fold: bool,
    /// The two bytes that are rarest in texts at large.
    probes: [Probe; 2],
    /// How often it may turn up in a million bytes.
    cost: u32,
}

/// How often a byte turns up among a thousand of an ordinary text. Only the
/// order of these matters, and a wrong guess costs time and nothing else.
fn share(b: u8) -> u32 {
    match b {
        b' ' => 140,
        b'e' => 80,
        b't' | b'a' | b'o' | b'i' | b'n' | b's' | b'r' => 50,
        b'l' | b'h' | b'd' | b'c' | b'u' | b'm' | b'p' => 25,
        b'f' | b'g' | b'y' | b'w' | b'b' | b'v' => 14,
        b'\n' | b'0'..=b'9' => 18,
        b'.' | b',' | b'"' | b'/' | b'-' | b'_' | b':' | b'=' => 10,
        b'k' | b'A'..=b'Z' | b'(' | b')' | b'\'' | b'\t' | b';' => 6,
        b'j' | b'q' | b'x' | b'z' | 0x80..=0xff => 3,
        _ => 2,
    }
}

impl Needle {
    fn new(bytes: &[u8], fold: bool) -> Self {
        let bytes = bytes[..bytes.len().min(LONGEST)].to_vec();
        let share = |i: usize| {
            let b = bytes[i];
            match fold && b.is_ascii_alphabetic() {
                true => share(b.to_ascii_lowercase()) + share(b.to_ascii_uppercase()),
                false => share(b),
            }
        };
        let mut places: Vec<usize> = (0..bytes.len()).collect();
        places.sort_by_key(|&i| share(i));
        let places = [places[0], places[1.min(places.len() - 1)]];
        let probes = places.map(|at| {
            let letter = fold && bytes[at].is_ascii_alphabetic();
            let mask = if letter { 0x20 } else { 0 };
            Probe {
                at,
                mask,
                byte: bytes[at] | mask,
            }
        });
        let other = if bytes.len() == 1 {
            1000
        } else {
            share(places[1])
        };
        let cost = share(places[0]) * other;
        Self {
            bytes,
            fold,
            probes,
            cost,
        }
    }

    /// The number of blocks at the front of TEXT in which no start passes
    /// both probes. A block of starts reaches past its end.
    #[inline]
    fn clear(&self, text: &[u8], blocks: usize) -> usize {
        match self.fold {
            true => self.pass::<true>(text, blocks),
            false => self.pass::<false>(text, blocks),
        }
    }
    fn pass<const FOLD: bool>(&self, text: &[u8], blocks: usize) -> usize {
        let [p, q] = self.probes;
        let front = text[p.at..].chunks_exact(WIDE);
        let back = text[q.at..].chunks_exact(WIDE);
        let mut starts = front.zip(back).take(blocks);
        let hit = |(x, y): (&[u8], &[u8])| {
            let mut any = 0;
            for (&x, &y) in x.iter().zip(y) {
                let (x, y) = match FOLD {
                    true => (x | p.mask, y | q.mask),
                    false => (x, y),
                };
                any |= u8::from(x == p.byte) & u8::from(y == q.byte);
            }
            any != 0
        };
        starts.position(hit).unwrap_or(blocks)
    }
    /// The high bit of each byte whose place passes both probes, of eight.
    #[inline(always)]
    fn hits(&self, text: &[u8], at: usize) -> u64 {
        let [x, y] = self
            .probes
            .map(|p| zeros((chunk(text, at + p.at) | splat(p.mask)) ^ splat(p.byte)));
        x & y
    }
    #[inline(always)]
    fn begins(&self, text: &[u8]) -> bool {
        self.same(&self.bytes, text)
    }
    /// Whether TEXT begins with KEY, which is all or a part of this needle.
    #[inline(always)]
    fn same(&self, key: &[u8], text: &[u8]) -> bool {
        match text.get(..key.len()) {
            Some(text) if self.fold => text.eq_ignore_ascii_case(key),
            Some(text) => text == key,
            None => false,
        }
    }
}

pub(super) struct Needles {
    list: Vec<Needle>,
    /// The length of the longest.
    reach: usize,
    /// A line with one of them matches, with nothing more to ask.
    pub(super) whole: bool,
}

impl Needles {
    /// None if there are none, or if they turn up so often that an automaton
    /// is faster. An LF in a needle stands for an end of the line.
    pub(super) fn new(p: &Prog) -> Option<Self> {
        if p.fragments || p.newline {
            return None;
        }
        let Found { mut list, whole } = search(p, 0, p.insts.len(), 0)?;
        let whole = whole && !p.icase;
        let cost: u32 = list.iter().map(|n| n.cost).sum();
        if cost > if whole { 200_000 } else { 20_000 } {
            return None;
        }
        // A letter outside ASCII can stand for one of these.
        for (letter, alien) in ALIENS {
            let has = |n: &Needle| n.bytes.to_ascii_lowercase().contains(&letter);
            if p.icase && p.charset == Charset::Utf8 && list.iter().any(has) {
                list.push(Needle::new(
                    alien.encode_utf8(&mut [0; 4]).as_bytes(),
                    false,
                ));
            }
        }
        let reach = list.iter().map(|n| n.bytes.len()).max()?;
        Some(Self { list, reach, whole })
    }

    /// The place of the first needle in TEXT, whose lines all end at an LF,
    /// where FROM is the start of a line. The place is in the line that the
    /// needle is about, or at its end.
    pub(super) fn find(&self, text: &[u8], from: usize) -> Option<usize> {
        let leads = |n: &Needle| n.bytes[0] == b'\n';
        let line = |i: usize, n: &Needle| i + usize::from(leads(n));
        // There may be no LF before the first line.
        if from == 0 {
            let first = |n: &Needle| leads(n) && n.same(&n.bytes[1..], text);
            if self.list.iter().any(first) {
                return Some(0);
            }
        }
        let mut at = from.saturating_sub(1);
        // The place of the first needle that starts in a word at AT.
        let word = |at: usize| {
            let mut hits = self.list.iter().fold(0, |all, n| all | n.hits(text, at));
            while hits != 0 {
                let i = at + hits.trailing_zeros() as usize / 8;
                if let Some(n) = self.list.iter().find(|n| n.begins(&text[i..])) {
                    return Some(line(i, n));
                }
                hits &= hits - 1;
            }
            None
        };
        // The next one can be close by.
        for _ in 0..4 {
            if text.len() - at >= 8 + self.reach {
                if let Some(place) = word(at) {
                    return Some(place);
                }
                at += 8;
            }
        }
        // Many blocks at a time for one needle, and a few in turn for more.
        let most = if self.list.len() == 1 { usize::MAX } else { 8 };
        loop {
            let left = (text.len() - at).saturating_sub(self.reach) / WIDE;
            if left == 0 {
                break;
            }
            let ahead = left.min(most);
            let clear = self
                .list
                .iter()
                .fold(ahead, |n, one| one.clear(&text[at..], n));
            at += clear * WIDE;
            if clear == ahead {
                continue;
            }
            if let Some(place) = (at..at + WIDE).step_by(8).find_map(word) {
                return Some(place);
            }
            at += WIDE;
        }
        (at..text.len()).find_map(|i| {
            let n = self.list.iter().find(|n| n.begins(&text[i..]))?;
            Some(line(i, n))
        })
    }
}

struct Found {
    list: Vec<Needle>,
    /// They are all that a match asks for.
    whole: bool,
}
impl Found {
    fn cost(&self) -> u32 {
        self.list.iter().map(|n| n.cost).sum()
    }
}

/// The letter that an instruction takes, if it is the only one.
fn letter(p: &Prog, inst: Inst) -> Option<Unit> {
    match inst {
        Inst::Rune(unit @ Unit::Scalar(_)) => Some(unit),
        Inst::Rune(unit @ Unit::Invalid(b)) if p.exact(b) => Some(unit),
        Inst::Bracket(i) => match (
            &p.brackets[i as usize].items[..],
            p.brackets[i as usize].negate,
        ) {
            (&[Item::Scalar(c)], false) => Some(Unit::Scalar(c)),
            _ => None,
        },
        _ => None,
    }
}

/// The arms of the alternation at PC, and where they meet again.
fn arms(p: &Prog, mut pc: usize, hi: usize) -> Option<(Vec<(usize, usize)>, usize)> {
    let mut arms = Vec::new();
    let mut meet = None;
    while let Inst::Split(a, b) = p.insts[pc] {
        let (a, b) = (a as usize, b as usize);
        let end = match p.insts.get(b.checked_sub(1)?) {
            Some(&Inst::Jmp(end)) if a == pc + 1 && b > a && end as usize >= b => end as usize,
            _ => break,
        };
        if *meet.get_or_insert(end) != end {
            break;
        }
        arms.push((a, b - 1));
        pc = b;
        if pc == end || arms.len() > MOST {
            break;
        }
    }
    let end = meet.filter(|&end| end <= hi)?;
    // The last arm falls through to where the others jump.
    arms.push((pc, end));
    Some((arms, end))
}

/// The best needles of the code from LO to HI, which is entered at LO alone
/// and left for HI alone.
fn search(p: &Prog, lo: usize, hi: usize, depth: usize) -> Option<Found> {
    // An instruction that no jump passes over is on every path. The first time
    // that a path comes to the next one, it comes from there.
    let mut passed = vec![0i32; hi - lo + 1];
    for pc in lo..hi {
        let targets = match p.insts[pc] {
            Inst::Split(a, b) => [a, b],
            Inst::Jmp(a) => [a, a],
            _ => continue,
        };
        for to in targets.map(|to| to as usize) {
            if to < lo || to > hi {
                return None;
            }
            if to > pc + 1 {
                passed[pc + 1 - lo] += 1;
                passed[to - lo] -= 1;
            }
        }
    }
    let mut best: Option<Found> = None;
    let mut offer = |found: Found| {
        if found.list.len() <= MOST && best.as_ref().is_none_or(|b| found.cost() < b.cost()) {
            best = Some(found);
        }
    };
    let mut run: Vec<u8> = Vec::new();
    // Nothing but what is in the run, and in runs before it.
    let mut whole = true;
    let mut runs = 0;
    let mut over = 0;
    let close = |run: &mut Vec<u8>, runs: &mut usize| -> Option<Found> {
        let bytes = std::mem::take(run);
        // Every line has an end.
        if bytes.is_empty() || bytes == b"\n" {
            *runs += usize::from(!bytes.is_empty());
            return None;
        }
        *runs += 1;
        Some(Found {
            whole: bytes.len() <= LONGEST,
            list: vec![Needle::new(&bytes, p.icase)],
        })
    };
    let mut found = Vec::new();
    let mut pc = lo;
    while pc < hi {
        over += passed[pc - lo];
        let inst = p.insts[pc];
        let mut next = pc + 1;
        if over > 0 {
            whole = false;
            found.extend(close(&mut run, &mut runs));
            pc = next;
            continue;
        }
        match inst {
            Inst::Save(_) | Inst::Clear(..) | Inst::Match => {}
            Inst::Jmp(to) if to as usize == next => {}
            Inst::Assert(Assert::LineStart | Assert::TextStart) => {
                if run != b"\n" {
                    found.extend(close(&mut run, &mut runs));
                    run.push(b'\n');
                }
            }
            Inst::Assert(Assert::LineEnd | Assert::TextEnd) => {
                // The start of a line can be its end too.
                run.push(b'\n');
                found.extend(close(&mut run, &mut runs));
            }
            Inst::Assert(_) => whole = false,
            Inst::Split(..) => {
                found.extend(close(&mut run, &mut runs));
                let arms = arms(p, pc, hi).filter(|_| depth < 8);
                let parts = arms.and_then(|(arms, end)| {
                    let parts: Option<Vec<Found>> = arms
                        .iter()
                        .map(|&(lo, hi)| search(p, lo, hi, depth + 1))
                        .collect();
                    parts.map(|parts| (parts, end))
                });
                if let Some((parts, end)) = parts {
                    runs += 1;
                    found.push(Found {
                        whole: parts.iter().all(|part| part.whole),
                        list: parts.into_iter().flat_map(|part| part.list).collect(),
                    });
                    // The code between is passed over, and so are its jumps.
                    over += (pc + 1..end).map(|pc| passed[pc - lo]).sum::<i32>();
                    next = end;
                } else {
                    whole = false;
                }
            }
            _ => match letter(p, inst) {
                Some(Unit::Scalar('\n')) => return None,
                Some(Unit::Invalid(b)) => run.push(b),
                Some(Unit::Scalar(c)) if c.is_ascii() || !p.icase => {
                    run.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
                }
                _ => {
                    whole = false;
                    found.extend(close(&mut run, &mut runs));
                }
            },
        }
        pc = next;
    }
    found.extend(close(&mut run, &mut runs));
    for mut one in found {
        one.whole &= whole && runs == 1;
        offer(one);
    }
    best
}

#[test]
fn few_letters_outside_ascii_fold_into_it() {
    let mut folds = Vec::new();
    for c in '\u{80}'..=char::MAX {
        let upper = super::single(c.to_uppercase(), c);
        let fold = [super::fold(c), super::fold(upper)];
        if let Some(letter) = fold.iter().find(|c| c.is_ascii()) {
            folds.push((*letter as u8, c));
        }
    }
    let mut expected = ALIENS.to_vec();
    expected.sort_by_key(|&(_, c)| c);
    assert_eq!(folds, expected);
}

#[test]
fn needles_are_in_every_match() {
    let list = |pattern: &str, icase| {
        let options = super::Options {
            icase,
            ..Default::default()
        };
        let re = super::Regex::new(pattern, options).unwrap();
        Needles::new(&re.0).map(|n| {
            let mut all: Vec<_> = n.list.iter().map(|n| n.bytes.clone()).collect();
            all.sort();
            let all: Vec<_> = all.iter().map(|b| b.escape_ascii().to_string()).collect();
            (all.join(" "), n.whole)
        })
    };
    for (pattern, icase, expected) in [
        ("^!", false, Some((r"\n!", true))),
        ("^$", false, Some((r"\n\n", true))),
        (" x$", false, Some((r" x\n", true))),
        ("abc|de$", false, Some((r"abc de\n", true))),
        ("(abc|(de|xy))", false, Some(("abc de xy", true))),
        ("(abc|(de|xy))?", false, None),
        ("(abc|(de|xy))z", false, Some(("abc de xy", false))),
        (r"[0-9]+[.][0-9]+", false, Some((".", false))),
        ("(xy)+", false, Some(("xy", false))),
        ("x(qz)*y", false, Some(("x", false))),
        ("ab{2,3}c", false, Some(("abb", false))),
        ("(quiz|[a-z])", false, None),
        ("a.*(quiz)", false, Some(("quiz", false))),
        ("[a-z]*", false, None),
        ("x|", false, None),
        ("^", false, None),
        ("e", false, Some(("e", true))),
        ("e[a-z]", false, None),
        ("Fork", true, Some((r"Fork \xe2\x84\xaa", false))),
        ("é!", true, Some(("!", false))),
        ("ab^c", false, Some((r"\nc", false))),
    ] {
        let expected = expected.map(|(s, whole)| (s.to_owned(), whole));
        assert_eq!(list(pattern, icase), expected, "{pattern}");
    }
}

#[test]
fn a_scan_for_needles_finds_the_first() {
    let re = super::Regex::new("ab$|^c|xyz", Default::default()).unwrap();
    let needles = Needles::new(&re.0).unwrap();
    let mut x = 1u64;
    for _ in 0..4000 {
        let mut text = Vec::new();
        while text.len() < 150 {
            x = x.wrapping_mul(6364136223846793005).wrapping_add(1);
            let mut bits = x >> 24;
            while bits > 1 {
                let piece = ["ab", "b", "c", " ", "xyz", "xy\n", "\n", "----------------"];
                text.extend_from_slice(piece[bits as usize & 7].as_bytes());
                bits >>= 6;
            }
        }
        text.push(b'\n');
        let mut from = 0;
        for line in text.split_inclusive(|&b| b == b'\n') {
            let mut start = from;
            let expected = text[from..].split_inclusive(|&b| b == b'\n').find(|line| {
                start += line.len();
                line.ends_with(b"ab\n")
                    || line.starts_with(b"c")
                    || line.windows(3).any(|w| w == b"xyz")
            });
            let found = needles.find(&text, from);
            assert_eq!(
                found.is_some(),
                expected.is_some(),
                "{from} {}",
                text.escape_ascii()
            );
            if let (Some(place), Some(line)) = (found, expected) {
                assert!(
                    (start - line.len()..start).contains(&place),
                    "{from} {place} {}",
                    text.escape_ascii()
                );
            }
            from += line.len();
        }
    }
}
