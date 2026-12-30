//! Texts of which every match has to contain one, for the search of many lines
//! at a time. Most lines hold none of them, and a scan for a few texts passes
//! those far faster than any automaton can.
use super::prefix::{chunk, find_last_byte, splat, zeros, Prefix};
use super::windows::Window;
use super::{Assert, Charset, Context, Inst, Item, Prog, Unit};
use bu_sys::places::in_block;

/// Starts looked at together.
const WIDE: usize = 64;
/// Starts looked at first.
const NEAR: usize = 32;
/// The most texts to look for at once.
const MOST: usize = 12;
/// The longest text to look for.
const LONGEST: usize = 64;

/// One byte of a text, at its distance from the start. With the bits of MASK
/// set, a letter has any case.
#[derive(Clone, Copy)]
struct Probe {
    at: usize,
    mask: u8,
    byte: u8,
}

struct Needle {
    /// With the bits of the mask at the same place set.
    bytes: Vec<u8>,
    masks: Vec<u8>,
    fold: bool,
    /// It stands for nothing but the letters that the pattern asks for.
    sure: bool,
    /// The two bytes that are rarest in texts at large.
    probes: [Probe; 2],
    /// How often it may turn up in a million bytes.
    cost: u32,
}

/// How often a byte turns up among a thousand of an ordinary text. Only the
/// order of these matters, and a wrong guess costs time and nothing else.
pub(super) fn share(b: u8) -> u32 {
    match b {
        b' ' => 140,
        b'e' => 80,
        b't' | b'a' | b'o' | b'i' | b'n' | b's' | b'r' => 50,
        b'l' | b'h' | b'd' | b'c' | b'u' | b'm' | b'p' => 25,
        b'f' | b'g' | b'y' | b'w' | b'b' | b'v' => 14,
        b'\n' | b'0'..=b'9' => 18,
        b'.' | b',' | b'"' | b'/' | b'-' | b'_' | b':' | b'=' => 10,
        b'k' | b'A'..=b'Z' | b'(' | b')' | b'\'' | b'\t' | b';' => 6,
        b'j' | b'q' | b'x' | b'z' => 3,
        // A script has many letters that start alike.
        0xc3 | 0xce | 0xcf | 0xd0 | 0xd1 | 0xe0..=0xef => 40,
        0x80..=0xbf => 8,
        0xc0..=0xff => 3,
        _ => 2,
    }
}

/// A text under construction, and what case can change in it.
#[derive(Clone, Default)]
struct Run {
    bytes: Vec<u8>,
    masks: Vec<u8>,
    /// As in `Needle`, and with none of the characters that `cases` has apart.
    loose: bool,
}

impl Run {
    fn push(&mut self, b: u8, fold: bool) {
        let mask = if fold && b.is_ascii_alphabetic() {
            0x20
        } else {
            0
        };
        self.bytes.push(b | mask);
        self.masks.push(mask);
    }

    /// Add C in any case. The cases of another length go to APART.
    fn letter(&mut self, p: &Prog, c: char, apart: &mut Vec<char>) {
        let mut bytes = c.to_string().into_bytes();
        let mut masks = vec![0; bytes.len()];
        let mut same = 0;
        for other in p.cases(c) {
            if other.len_utf8() != c.len_utf8() {
                apart.push(other);
                continue;
            }
            same += 1;
            for (i, b) in other.encode_utf8(&mut [0; 4]).bytes().enumerate() {
                masks[i] |= bytes[i] ^ b;
            }
        }
        for (b, mask) in bytes.iter_mut().zip(&masks) {
            *b |= mask;
        }
        let bits: u32 = masks.iter().map(|m| m.count_ones()).sum();
        self.loose |= same != 1 << bits;
        self.bytes.extend(bytes);
        self.masks.extend(masks);
    }
}

impl Needle {
    fn new(run: Run) -> Self {
        let Run {
            mut bytes,
            mut masks,
            loose,
        } = run;
        bytes.truncate(LONGEST);
        masks.truncate(LONGEST);
        let share = |i: usize| {
            let (byte, mask) = (bytes[i], masks[i]);
            let passes = (0..=mask).filter(|free| free & !mask == 0);
            passes.map(|free| share(byte ^ free)).sum::<u32>()
        };
        let mut places: Vec<usize> = (0..bytes.len()).collect();
        places.sort_by_key(|&i| share(i));
        let places = [places[0], places[1.min(places.len() - 1)]];
        let probes = places.map(|at| Probe {
            at,
            mask: masks[at],
            byte: bytes[at],
        });
        let other = if bytes.len() == 1 {
            1000
        } else {
            share(places[1])
        };
        let cost = share(places[0]) * other;
        Self {
            fold: masks.iter().any(|&mask| mask != 0),
            sure: !loose,
            bytes,
            masks,
            probes,
            cost,
        }
    }

    /// The number of blocks at the front of TEXT in which no start passes
    /// both probes. A block of starts reaches past its end.
    #[inline]
    fn clear<const WIDE: usize>(&self, text: &[u8], blocks: usize) -> usize {
        match self.fold {
            true => self.pass::<true, WIDE>(text, blocks),
            false => self.pass::<false, WIDE>(text, blocks),
        }
    }
    fn pass<const FOLD: bool, const WIDE: usize>(&self, text: &[u8], blocks: usize) -> usize {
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
    /// The places in the block at AT that pass both probes, where no letter has another case.
    #[inline(always)]
    fn places(&self, text: &[u8], at: usize) -> u64 {
        let [x, y] = self.probes.map(|p| {
            let block = text[at + p.at..].first_chunk();
            block.map_or(u64::MAX, |block| in_block(block, p.byte))
        });
        x & y
    }
    #[inline(always)]
    fn begins(&self, text: &[u8]) -> bool {
        self.same(0, text)
    }
    /// Whether TEXT begins with this needle from the byte at FROM on.
    #[inline(always)]
    fn same(&self, from: usize, text: &[u8]) -> bool {
        let key = &self.bytes[from..];
        match text.get(..key.len()) {
            Some(text) if self.fold => {
                let mut all = text.iter().zip(&self.masks[from..]).zip(key);
                all.all(|((b, mask), key)| b | mask == *key)
            }
            Some(text) => text == key,
            None => false,
        }
    }
}

pub(super) struct Needles {
    list: Vec<Needle>,
    /// The length of the longest.
    reach: usize,
    /// A line with one of them that is sure matches, with nothing more to ask but
    /// what has to hold before and after it.
    whole: bool,
    edges: [Option<Assert>; 2],
    /// What to look for in place of the list, where that is far rarer.
    window: Option<Window>,
}

impl Needles {
    /// None if there are none, or if they turn up so often that an automaton
    /// is faster. An LF in a needle stands for an end of the line.
    pub(super) fn new(p: &Prog) -> Option<Self> {
        if p.fragments || p.newline {
            return None;
        }
        let mut apart = Vec::new();
        let found = search(p, 0, p.insts.len(), 0, &mut apart);
        let found = found.filter(|f| f.cost() <= if f.whole { 200_000 } else { 20_000 });
        if !found.as_ref().is_some_and(|found| found.whole) {
            let most = found.as_ref().map_or(40_000, |found| found.cost() / 4);
            let window = Window::new(p).filter(|window| window.cost <= most);
            if window.is_some() {
                return Some(Self {
                    list: Vec::new(),
                    reach: 0,
                    whole: false,
                    edges: [None; 2],
                    window,
                });
            }
        }
        let Found {
            mut list,
            whole,
            edges,
        } = found?;
        // A letter can have a case of another length, which hardly any text has.
        apart.sort_unstable();
        apart.dedup();
        list.extend(apart.into_iter().map(|c| {
            let bytes = c.to_string().into_bytes();
            Needle::new(Run {
                masks: vec![0; bytes.len()],
                bytes,
                loose: true,
            })
        }));
        let reach = list.iter().map(|n| n.bytes.len()).max()?;
        Some(Self {
            list,
            reach,
            whole,
            edges,
            window: None,
        })
    }

    /// Whether a place that `find` gives is always where the first PREFIX of its line starts.
    pub(super) fn is(&self, prefix: &Prefix) -> bool {
        match &self.list[..] {
            [n] => !n.fold && n.sure && prefix.is(&n.bytes),
            _ => false,
        }
    }
    /// Whether an automaton finds many of them faster.
    pub(super) fn slow(&self) -> bool {
        self.list.len() > 2
    }

    /// Whether `count` can count, which takes a pass for each byte of a needle.
    pub(super) fn counts(&self) -> bool {
        let bytes = || self.list.iter().flat_map(|n| &n.bytes);
        self.whole
            && self.edges == [None; 2]
            && self.list.iter().all(|n| n.sure)
            && bytes().count() <= 12
            && !bytes().any(|&b| b == b'\n')
    }

    /// How many lines at the front of TEXT have a needle, and where the first one starts
    /// that was not looked at. It takes the same time however many there are.
    pub(super) fn count(&self, text: &[u8]) -> (usize, usize) {
        const BLOCK: usize = 256;
        const TOP: u64 = 0x80 << 56 | 0x80 << 48 | 0x80 << 40 | 0x80 << 32 | 0x8080_8080;
        let (mut count, mut at) = (0, 0);
        let mut carry = false;
        while let Some(block) = text[at..].get(..BLOCK + self.reach) {
            let mut hits = [0; BLOCK];
            for n in &self.list {
                let mut same = [u8::MAX; BLOCK];
                for (i, (&byte, &mask)) in n.bytes.iter().zip(&n.masks).enumerate() {
                    for (same, &b) in same.iter_mut().zip(&block[i..i + BLOCK]) {
                        *same &= if b | mask == byte { u8::MAX } else { 0 };
                    }
                }
                hits.iter_mut()
                    .zip(&same)
                    .for_each(|(hit, same)| *hit |= same);
            }
            // A sum carries from a hit through the ones of the bytes after it to the first
            // LF, whose top bit is clear. So that bit says that its line has a hit.
            let mut lines = 0;
            for at in (0..BLOCK).step_by(8) {
                let ends = zeros(chunk(block, at) ^ splat(b'\n'));
                let (sum, over) = (chunk(&hits, at) & TOP).overflowing_add(!ends);
                let (sum, more) = sum.overflowing_add(u64::from(carry));
                carry = over | more;
                lines += (sum & ends) >> 7;
            }
            // A line with a hit takes two bytes, so this is 128 at most.
            count += (lines.wrapping_mul(splat(1)) >> 56) as usize;
            at += BLOCK;
        }
        (
            count,
            find_last_byte(&text[..at], b'\n').map_or(0, |i| i + 1),
        )
    }

    /// The place of the first needle in TEXT, whose lines all end at an LF,
    /// where FROM is the start of a line. The place is in the line that the
    /// needle is about, or at its end. With it comes whether that line has a
    /// match for sure.
    pub(super) fn find(&self, p: &Prog, text: &[u8], from: usize) -> Option<(usize, bool)> {
        if let Some(window) = &self.window {
            return Some((window.find(text, from)?, false));
        }
        let leads = |n: &Needle| n.bytes[0] == b'\n';
        let edged = self.whole && self.edges != [None; 2];
        // Whether what is around N allows it, where START is past its first LF.
        let stands = |start: usize, n: &Needle| {
            if !edged || !n.sure {
                return true;
            }
            let ends = usize::from(leads(n)) + usize::from(n.bytes.ends_with(b"\n"));
            let places = [start, start + n.bytes.len() - ends];
            let mut all = self.edges.iter().zip(places);
            all.all(|(edge, at)| {
                edge.is_none_or(|edge| Context::at(text, at, p).holds(edge, false, (true, true)))
            })
        };
        let line = |i: usize, n: &Needle| (i + usize::from(leads(n)), self.whole && n.sure);
        // There may be no LF before the first line.
        if from == 0 {
            let first = |n: &&Needle| leads(n) && n.same(1, text) && stands(0, n);
            if let Some(n) = self.list.iter().find(first) {
                return Some((0, self.whole && n.sure));
            }
        }
        let mut at = from.saturating_sub(1);
        // The place of the first needle in LIST that starts in a word at AT.
        let word = |list: &[Needle], at: usize| {
            let mut hits = list.iter().fold(0, |all, n| all | n.hits(text, at));
            while hits != 0 {
                let i = at + hits.trailing_zeros() as usize / 8;
                if let Some(n) = list
                    .iter()
                    .find(|n| n.begins(&text[i..]) && stands(line(i, n).0, n))
                {
                    return Some(line(i, n));
                }
                hits &= hits - 1;
            }
            None
        };
        // The first of the needles in LIST that starts from AT to END.
        let block = |list: &[Needle], at: usize, end: usize| {
            if end - at == WIDE && !list.iter().any(|n| n.fold) {
                let mut hits = list.iter().fold(0, |all, n| all | n.places(text, at));
                while hits != 0 {
                    let i = at + hits.trailing_zeros() as usize;
                    let begins = |n: &&Needle| n.begins(&text[i..]) && stands(line(i, n).0, n);
                    if let Some(n) = list.iter().find(begins) {
                        return Some(line(i, n));
                    }
                    hits &= hits - 1;
                }
                return None;
            }
            // An iterator with steps stays a call for each word.
            let mut at = at;
            while at < end {
                if let Some(place) = word(list, at) {
                    return Some(place);
                }
                at += 8;
            }
            None
        };
        // The next one can be close by.
        if text.len() - at >= NEAR + self.reach {
            let near = |n: &Needle| n.clear::<NEAR>(&text[at..], 1) == 0;
            if self.list.iter().any(near) {
                if let Some(place) = block(&self.list, at, at + NEAR) {
                    return Some(place);
                }
            }
            at += NEAR;
        }
        // Many blocks at a time for one needle, and a few in turn for more, since
        // what the first of them pass is lost if the last finds a place.
        let mut most = if self.list.len() == 1 { usize::MAX } else { 1 };
        loop {
            let left = (text.len() - at).saturating_sub(self.reach) / WIDE;
            if left == 0 {
                break;
            }
            let ahead = left.min(most);
            let clear = self
                .list
                .iter()
                .fold(ahead, |n, one| one.clear::<WIDE>(&text[at..], n));
            at += clear * WIDE;
            if clear == ahead {
                most =
                    most.saturating_mul(2)
                        .min(if self.list.len() == 1 { usize::MAX } else { 8 });
                continue;
            }
            // Most often only one of them needs a closer look.
            let mut list = &self.list[..];
            if list.len() > 1 {
                let near = |n: &Needle| n.clear::<WIDE>(&text[at..], 1) == 0;
                let first = list.iter().position(near).unwrap_or(0);
                let last = list.iter().rposition(near).unwrap_or(first);
                list = &list[first..=last];
            }
            if let Some(place) = block(list, at, at + WIDE) {
                return Some(place);
            }
            at += WIDE;
        }
        (at..text.len()).find_map(|i| {
            let begins = |n: &&Needle| n.begins(&text[i..]) && stands(line(i, n).0, n);
            let n = self.list.iter().find(begins)?;
            Some(line(i, n))
        })
    }
}

struct Found {
    list: Vec<Needle>,
    /// They are all that a match asks for, between the edges.
    whole: bool,
    /// What has to hold where a match starts, and where it ends.
    edges: [Option<Assert>; 2],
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
/// and left for HI alone. The cases of letters that no needle has go to APART.
fn search(p: &Prog, lo: usize, hi: usize, depth: usize, apart: &mut Vec<char>) -> Option<Found> {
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
    let mut run = Run::default();
    // Nothing but what is in the run, and in runs before it.
    let mut whole = true;
    let mut runs = 0;
    let mut over = 0;
    let close = |run: &mut Run, runs: &mut usize| -> Option<Found> {
        let run = std::mem::take(run);
        // Every line has an end.
        if run.bytes.is_empty() || run.bytes == b"\n" {
            *runs += usize::from(!run.bytes.is_empty());
            return None;
        }
        *runs += 1;
        Some(Found {
            whole: run.bytes.len() <= LONGEST,
            list: vec![Needle::new(run)],
            edges: [None; 2],
        })
    };
    let mut found = Vec::new();
    let mut edges = [None; 2];
    let first = (lo..hi).find(|&pc| !matches!(p.insts[pc], Inst::Save(_)));
    let first = first.unwrap_or(hi);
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
            Inst::Save(_) | Inst::Reset(_) | Inst::Match => {}
            Inst::Jmp(to) if to as usize == next => {}
            Inst::Assert(Assert::LineStart | Assert::TextStart) => {
                if run.bytes != b"\n" {
                    found.extend(close(&mut run, &mut runs));
                    run.push(b'\n', false);
                }
            }
            Inst::Assert(Assert::LineEnd | Assert::TextEnd) => {
                // The start of a line can be its end too.
                run.push(b'\n', false);
                found.extend(close(&mut run, &mut runs));
            }
            Inst::Assert(edge) if depth == 0 && edges[1].is_none() => {
                found.extend(close(&mut run, &mut runs));
                edges[usize::from(runs > 0)] = Some(edge);
                // Two at the start, or something before that is not text.
                whole &= pc == first || runs > 0;
            }
            Inst::Assert(_) => whole = false,
            Inst::Split(..) => {
                found.extend(close(&mut run, &mut runs));
                let arms = arms(p, pc, hi).filter(|_| depth < 8);
                let parts = arms.and_then(|(arms, end)| {
                    let parts: Option<Vec<Found>> = arms
                        .iter()
                        .map(|&(lo, hi)| search(p, lo, hi, depth + 1, apart))
                        .collect();
                    parts.map(|parts| (parts, end))
                });
                if let Some((parts, end)) = parts {
                    runs += 1;
                    found.push(Found {
                        whole: parts.iter().all(|part| part.whole),
                        list: parts.into_iter().flat_map(|part| part.list).collect(),
                        edges: [None; 2],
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
                Some(Unit::Invalid(b)) => run.push(b, false),
                Some(Unit::Scalar(c)) if p.icase && p.charset == Charset::Utf8 => {
                    run.letter(p, c, apart);
                }
                Some(Unit::Scalar(c)) if c.is_ascii() || !p.icase => {
                    for b in c.encode_utf8(&mut [0; 4]).bytes() {
                        run.push(b, p.icase);
                    }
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
        one.edges = edges;
        offer(one);
    }
    best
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
        (r"[^ ]+[.][^ ]+", false, Some((".", false))),
        ("(xy)+", false, Some(("xy", false))),
        ("x(qz)*[^y]", false, Some(("x", false))),
        ("ab{2,3}c", false, Some(("abb", false))),
        ("(quiz|[a-z])", false, None),
        ("a.*(quiz)", false, Some(("quiz", false))),
        ("[a-z]*", false, None),
        ("x|", false, None),
        ("^", false, None),
        ("e", false, Some(("e", true))),
        ("e[a-z]", false, None),
        ("Fork", true, Some(("fork", true))),
        ("é!", true, Some((r"\xc3\xa9!", true))),
        ("si", true, Some((r"si \xc4\xb1 \xc5\xbf", true))),
        ("да", true, Some((r"\xd0\xb4\xd0\xb0", true))),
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
            let found = needles.find(&re.0, &text, from);
            assert_eq!(
                found.map(|(_, sure)| sure),
                expected.map(|_| true),
                "{from} {}",
                text.escape_ascii()
            );
            if let (Some((place, true)), Some(line)) = (found, expected) {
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

#[test]
fn needles_in_any_case_miss_no_line() {
    let pieces = "é É s S ſ i ı σ Σ ς р Р ɐ Ɐ à ÿ Ÿ Ѐ ß ẞ x \n \n";
    let pieces: Vec<&str> = pieces.split(' ').collect();
    let mut x = 1u64;
    let mut take = |most: u64| {
        x = x.wrapping_mul(6364136223846793005).wrapping_add(1);
        pieces[(x >> 32) as usize % pieces.len().min(most as usize)]
    };
    let options = super::Options {
        icase: true,
        ..Default::default()
    };
    for round in 0..3000 {
        let pattern: String = (0..1 + round % 4).map(|_| take(20)).collect();
        let re = super::Regex::new(&pattern, options).unwrap();
        let needles = Needles::new(&re.0).unwrap();
        let text: String = (0..100).map(|_| take(99)).collect::<String>() + "\n";
        let mut from = 0;
        for line in text.split_inclusive('\n') {
            let found = needles.find(&re.0, text.as_bytes(), from);
            let hit = re.is_match(line.trim_end_matches('\n')).unwrap();
            let here = found.filter(|found| found.0 < from + line.len());
            assert!(here.is_some() || !hit, "{pattern} {line:?}");
            assert!(hit || here.is_none_or(|here| !here.1), "{pattern} {line:?}");
            from += line.len();
        }
    }
}
