//! Capture slots and back-reference execution derived from Breenix libc
//! regex/exec.rs. Only a back-reference needs to explore losing histories.
use super::{dfa, Assert, Captures, Context, Error, Inst, Prog};
use std::collections::HashSet;

const NONE: usize = usize::MAX;
/// The start and the end of each group, and where the rounds of loops began.
///
/// If the program has a `Reset`, the starts and the ends follow again, as they were when a
/// group last closed with text in it. A round that does not count goes back to that, if its
/// group had matched by then. All groups do, so one around it can start where it did at
/// that time, as in GNU's programs. With back-references, that would be a wrong text to
/// compare. There a round does not count only if the group's last one had text and ended
/// at the same place, and the groups around it stay as they are.
type Slots = Vec<usize>;

#[cfg(test)]
thread_local! {
    static TRIES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[test]
fn repeated_unit_skips_unequal_ascii_but_keeps_scalar_starts() {
    let re = crate::Regex::new(r"(.)\1\1", Default::default()).unwrap();
    let before = TRIES.get();
    assert_eq!(
        re.captures("abcaabbccc").unwrap().unwrap(),
        [Some(7..10), Some(7..8)]
    );
    assert_eq!(TRIES.get() - before, 1);
    assert_eq!(re.find("abééé"), Ok(Some(2..8)));
    let folded = crate::Regex::new(
        r"([a-z])\1",
        crate::Options {
            icase: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(folded.find("sſ"), Ok(Some(0..3)));
}

fn blank(p: &Prog) -> Slots {
    let groups = 2 * (p.nsub + 1);
    let kept = if p.resets { groups } else { 0 };
    vec![NONE; groups + p.rounds as usize + kept]
}

/// Do what INST, a `Save` or a `Reset`, does at POS. CHANGE gets each slot that changes,
/// with what it held.
fn mark(p: &Prog, inst: Inst, slots: &mut Slots, pos: usize, mut change: impl FnMut(usize, usize)) {
    let groups = 2 * (p.nsub + 1);
    let kept = groups + p.rounds as usize;
    let mut set = |slots: &mut Slots, i: usize, to: usize| {
        if slots[i] != to {
            change(i, slots[i]);
            slots[i] = to;
        }
    };
    let k = match inst {
        Inst::Save(k) => k as usize,
        Inst::Reset(n) => 2 * n as usize + 1,
        _ => unreachable!(),
    };
    if !p.resets || k >= groups {
        return set(slots, k, pos);
    }
    let closes = k % 2 == 1;
    let empty = closes && slots[k - 1] == pos;
    let last = slots[kept + k];
    let (first, spare) = if p.backrefs {
        (k - k % 2, last == pos && slots[kept + k - k % 2] != pos)
    } else {
        (0, last != NONE)
    };
    if empty && matches!(inst, Inst::Reset(_)) && spare {
        for i in first..groups {
            let old = slots[kept + i];
            set(slots, i, old);
        }
        return;
    }
    set(slots, k, pos);
    if closes && slots[k - 1] != pos {
        for i in 0..groups {
            let now = slots[i];
            set(slots, kept + i, now);
        }
    }
}

/// The match and the groups that sed 4.9 of Debian 13 shows. They stand for one rule: a group
/// keeps what it took in the last round that it took part in.
#[test]
fn a_repeated_group_keeps_its_last_text() {
    for (pattern, text, expected) in [
        ("(a|b(c))*", "bca", "bca|a|c"),
        ("((a)|b)*", "ab", "ab|b|a"),
        ("((a)|(b))*", "aba", "aba|a|a|b"),
        ("((a)|b){2}", "ab", "ab|b|a"),
        ("((a)|b){1,3}", "ab", "ab|b|a"),
        ("((a)|b)+", "ab", "ab|b|a"),
        ("(b(c?))*", "bcb", "bcb|b|"),
        ("(b(c)?)*", "bcb", "bcb|b|c"),
        ("(a|)*", "a", "a|a"),
        ("(a|){3}", "a", "a|"),
        ("(x|(a?))*", "axa", "axa|a|a"),
        ("((a*)*b)*", "aabb", "aabb|aabb|aa"),
        // The first way, not the longest group.
        ("(a|ab)(c|bcd)(d*)", "abcd", "abcd|a|bcd|"),
        (r"((foo)|bar)*-\2", "foobar-foo", "foobar-foo|bar|foo"),
        ("^(([a-z]+)(=([0-9]+))?,?)*$", "a=1,b", "a=1,b|b|b|=1|1"),
    ] {
        let re = crate::Regex::new(pattern, crate::Options::default()).unwrap();
        let groups = re.captures(text).unwrap().unwrap();
        let groups: Vec<_> = groups
            .iter()
            .map(|span| span.clone().map_or("", |span| &text[span]))
            .collect();
        assert_eq!(groups.join("|"), expected, "{pattern} {text}");
    }
}

/// As Debian's grep -E has them, except that it takes an empty text for some of these too.
#[test]
fn a_reference_has_the_text_before_an_empty_round() {
    for (pattern, text, matches) in [
        (r"^(([^,]*)*,){2}\2$", "one,two,two", true),
        (r"^(([^,]*)*,){2}\2$", "one,two,one", false),
        (r"^(([^,]*)*,){1,2}\2$", "one,two,two", true),
        (r"^(([^,]*)*,)+\2$", "one,two,two", true),
        (r"^(([^,]*)+,){2}\2$", "one,two,two", true),
        (r"^(([^,]*)*,){2}\2$", "one,,", true),
        // The group around it starts where its own round does.
        (r"^(([^,]*)*,)*\1$", "one,,,", true),
        (r"^((a?)*b){2}\1$", "abbb", true),
        (r"^(((a?)*b)*c){2}\3$", "abcabca", true),
    ] {
        let re = crate::Regex::new(pattern, crate::Options::default()).unwrap();
        assert_eq!(re.is_match(text), Ok(matches), "{pattern} {text}");
        assert_eq!(re.find(text).map(|m| m.is_some()), Ok(matches));
    }
}

#[test]
fn successive_backrefs() {
    let re = crate::Regex::new(r"(.)\1", crate::Options::default()).unwrap();
    let text = "a".repeat(65_536);
    let start = std::time::Instant::now();
    let mut from = 0;
    let mut count = 0;
    while let Some(span) = re.find_at(&text, from).unwrap() {
        assert_eq!(span, from..from + 2);
        from = span.end;
        count += 1;
        assert!(start.elapsed().as_secs() < 5, "{count} matches in 5 s");
    }
    assert_eq!(count, 32_768);
}

#[test]
fn early_backref_in_large_record() {
    let re = crate::Regex::new(r"(.)\1", crate::Options::default()).unwrap();
    let text = format!("aa{}", "xy".repeat(4 << 20));
    assert_eq!(re.find(&text), Ok(Some(0..2)));
}

#[test]
fn backref_with_long_greedy_tail() {
    let re = crate::Regex::new(r"(.)\1.*", crate::Options::default()).unwrap();
    let text = format!("aa{}", "xy".repeat(150_000));
    assert_eq!(re.find(&text), Ok(Some(0..text.len())));
}

#[test]
fn subset_and_tags_agree_with_exhaustive_paths() {
    // Force the same small programs through both executors, including
    // nullable cycles, overlapping starts and jumps relocated by repeats.
    for pattern in [
        "(a|ab)*b?",
        "(a?)*",
        "(a|b){0,3}(ab|b)",
        "(a*)(a*)",
        "(a|aa)+",
        "(a*)*b",
        "a.*b|b",
        "(a?)(b?)$",
    ] {
        let p =
            crate::compile::parse(pattern.as_bytes(), crate::Options::default(), false).unwrap();
        for bits in 1u32..64 {
            let text: String = (0..bits.ilog2())
                .map(|i| if bits & (1 << i) == 0 { 'a' } else { 'b' })
                .collect();
            let expected = backtrack(&p, text.as_bytes(), 0, false, (true, true)).unwrap();
            assert_eq!(
                dfa::find(&p, text.as_bytes(), 0, (true, true)),
                expected.as_ref().and_then(|caps| caps[0].clone()),
                "{pattern} {text:?}"
            );
            assert_eq!(
                search(&p, text.as_bytes(), 0, (true, true)).unwrap(),
                expected,
                "{pattern} {text:?}"
            );
        }
    }
}

#[test]
fn relaxed_search_agrees_with_exhaustive_paths() {
    for pattern in [r"(.+);\1;", r"(.*)\1$", r"^(a?)\1|b", r"(.)\1.*a"] {
        let p =
            crate::compile::parse(pattern.as_bytes(), crate::Options::default(), false).unwrap();
        for text in ["", "aa", "aba", "x;é;é;", "aabbba", "éé\nba", "ba;ba;a;"] {
            assert_eq!(
                search(&p, text.as_bytes(), 0, (true, true)).unwrap(),
                backtrack(&p, text.as_bytes(), 0, false, (true, true)).unwrap(),
                "{pattern} {text:?}"
            );
        }
    }
}

#[test]
fn a_question_about_back_references_ends_at_the_first_match() {
    for pattern in [r"(.+);\1;", r"(.*)\1$", r"^(a?)\1|b", r"(a|ab)\1c"] {
        let re = crate::Regex::new(pattern, Default::default()).unwrap();
        for text in ["", "aa", "aba", "x;é;é;", "ababc", "éé\nba", "c"] {
            let found = re.find(text).unwrap().is_some();
            assert_eq!(re.is_match(text), Ok(found), "{pattern} {text:?}");
        }
    }
    let re = crate::Regex::new(r"^([a-z]+)\1$", Default::default()).unwrap();
    let text = "a".repeat(22_000);
    assert_eq!(re.find(&text), Err(Error::Limit));
    assert_eq!(re.is_match(&text), Ok(true));
}

fn public(p: &Prog, slots: Slots) -> Captures {
    slots
        .chunks_exact(2)
        .take(p.nsub + 1)
        .map(|pair| (pair[1] != NONE).then_some(pair[0]..pair[1]))
        .collect()
}

pub(super) fn search(
    p: &Prog,
    text: &[u8],
    from: usize,
    edges: (bool, bool),
) -> Result<Option<Captures>, Error> {
    if from > text.len() || !p.fragments && !p.charset.is_boundary(text, from) {
        return Err(Error::Offset);
    }
    if p.backrefs {
        return backtrack(p, text, from, !p.fragments, edges);
    }
    let Some(span) = dfa::find(p, text, from, edges) else {
        return Ok(None);
    };
    if p.nsub == 0 {
        return Ok(Some(vec![Some(span)]));
    }
    // The DFA fixes the span. Replay only this region with capture registers. The
    // first way to a place wins, where the first target of each branch goes first.
    let mut current = vec![(0u32, blank(p))];
    let mut pos = span.start;
    loop {
        let cx = Context::at(text, pos, p);
        let mut next = Vec::new();
        let mut seen = HashSet::new();
        while let Some((pc, mut slots)) = current.pop() {
            if !seen.insert(pc) {
                continue;
            }
            match p.insts[pc as usize] {
                Inst::Match if pos == span.end => return Ok(Some(public(p, slots))),
                Inst::Match => {}
                Inst::Split(a, b) => {
                    current.push((b, slots.clone()));
                    current.push((a, slots));
                }
                Inst::Jmp(a) => current.push((a, slots)),
                inst @ (Inst::Save(_) | Inst::Reset(_)) => {
                    mark(p, inst, &mut slots, pos, |_, _| {});
                    current.push((pc + 1, slots));
                }
                Inst::Assert(a) => {
                    if cx.holds(a, p.newline, edges) {
                        current.push((pc + 1, slots));
                    }
                }
                inst => {
                    if pos < span.end && cx.next.is_some_and(|c| p.takes(inst, c)) {
                        next.push((pc + 1, slots));
                    }
                }
            }
        }
        if next.is_empty() {
            return Err(Error::Pattern);
        }
        next.reverse();
        current = next;
        pos += cx.next.unwrap().width();
    }
}

/// The most steps that one search takes.
const STEPS: usize = 50_000_000;

pub(super) fn charge(steps: &mut usize) -> Result<(), Error> {
    *steps += 1;
    if *steps > STEPS {
        return Err(Error::Limit);
    }
    Ok(())
}

#[test]
fn reference_charges_matching_and_mismatching_scalars() {
    let p = crate::compile::parse(br"(..)\1", crate::Options::default(), false).unwrap();
    let mut steps = 49_999_999;
    assert_eq!(
        reference(
            &p,
            "éaéb".as_bytes(),
            3,
            &[0, NONE, 0, 3],
            1,
            &mut steps,
            None
        ),
        Err(Error::Limit)
    );
}

fn reference(
    p: &Prog,
    text: &[u8],
    pos: usize,
    slots: &[usize],
    n: usize,
    steps: &mut usize,
    partial: Option<&mut usize>,
) -> Result<Option<usize>, Error> {
    let (a, b) = (slots[2 * n], slots[2 * n + 1]);
    if b == NONE || (partial.is_none() && !p.icase && b - a > text.len() - pos) {
        return Ok(None);
    }
    let mut right = pos;
    for x in p.charset.units(&text[a..b]) {
        if let (true, bu_bytes::Unit::Invalid(b)) = (p.fragments, x) {
            charge(steps)?;
            if text.get(right) != Some(&b) {
                return Ok(None);
            }
            right += 1;
            continue;
        }
        let Some(y) = p.charset.units(&text[right..]).next() else {
            if let Some(first) = partial {
                *first = (*first).min(slots[0]);
            }
            return Ok(None);
        };
        charge(steps)?;
        if !x.equal(y, |a, b| p.same(a, b)) {
            return Ok(None);
        }
        right += y.width();
    }
    Ok(Some(right))
}

enum Step {
    Try(u32, usize),
    Exit(u32, usize, usize),
    RestoreSlot(usize, usize),
}

// Iterative undo stack.
// Exhaustion is an error even if a shorter match was already found.
fn backtrack(
    p: &Prog,
    text: &[u8],
    from: usize,
    filter: bool,
    edges: (bool, bool),
) -> Result<Option<Captures>, Error> {
    filtered(p, text, from, filter, edges, false)
}

/// As `paths` says. Most texts take fewer steps than the filter alone.
fn filtered(
    p: &Prog,
    text: &[u8],
    from: usize,
    filter: bool,
    edges: (bool, bool),
    any: bool,
) -> Result<Option<Captures>, Error> {
    if filter {
        let few = STEPS - 1000 - 16 * (text.len() - from).min(1 << 20);
        match paths(p, text, from, false, None, edges, any, few) {
            Err(Error::Limit) => {}
            found => return found,
        }
    }
    paths(p, text, from, filter, None, edges, any, 0)
}

/// Whether P, which has back-references, matches in TEXT. This ends at the
/// first match, where finding its span and groups compares all others to it.
pub(super) fn is_match(p: &Prog, text: &[u8]) -> Result<bool, Error> {
    Ok(filtered(p, text, 0, !p.fragments, (true, true), true)?.is_some())
}

pub(super) fn separator(
    p: &Prog,
    text: &[u8],
    from: usize,
) -> Result<(Option<std::ops::Range<usize>>, usize), Error> {
    let mut live = text.len();
    // Candidate filtering discards incomplete paths, exactly the ones
    // needed here. Keep the normal backtracking work limit.
    let caps = paths(
        p,
        text,
        from,
        false,
        Some(&mut live),
        (true, true),
        false,
        0,
    )?;
    Ok((caps.and_then(|mut v| v[0].take()), live))
}

// A leading single-unit capture followed by immediate references must
// repeat the same byte when the first unit is ASCII and folding is off.
// Bound the lookahead even for a long chain of references.
fn repeated_unit(p: &Prog) -> usize {
    if p.icase || p.fragments {
        return 0;
    }
    match p.insts.as_slice() {
        [Inst::Save(0), Inst::Save(2), Inst::Rune(_)
        | Inst::Bracket(_)
        | Inst::Word(_)
        | Inst::Space(_)
        | Inst::Any
        | Inst::AnyButNewline, Inst::Save(3), rest @ ..] => rest
            .iter()
            .take(8)
            .take_while(|op| matches!(op, Inst::Backref(1)))
            .count(),
        _ => 0,
    }
}

#[allow(clippy::too_many_arguments)]
fn paths(
    p: &Prog,
    text: &[u8],
    from: usize,
    filter: bool,
    mut live: Option<&mut usize>,
    edges: (bool, bool),
    any: bool,
    mut steps: usize,
) -> Result<Option<Captures>, Error> {
    let mut work = blank(p);
    let mut stack = Vec::new();
    // Without a loop, each path has a pattern-bounded reach. Try starts
    // lazily so an early match never pays for the rest of the record.
    // Only unbounded repeats emit backward jumps.
    let filter = filter
        && p.insts.iter().enumerate().any(
            |(pc, inst)| matches!(inst, Inst::Jmp(to) | Inst::Split(to, _) if *to as usize <= pc),
        );
    let candidates = if filter {
        super::candidates::search(p, text, from, &mut steps, edges)?
    } else {
        super::candidates::Candidates {
            starts: Vec::new(),
            exits: vec![None; p.insts.len()],
        }
    };
    let mut starts = candidates.starts.into_iter().rev();
    // Nothing can start past the first place.
    let first = p.insts.iter().find(|inst| !matches!(inst, Inst::Save(_)));
    let start = Assert::LineStart;
    let anchored = live.is_none()
        && !p.newline
        && matches!(first, Some(Inst::Assert(a)) if *a == start || *a == Assert::TextStart);
    // Partial separators must retain incomplete starts.
    let repeats = if live.is_none() { repeated_unit(p) } else { 0 };
    let mut byte_starts =
        (from..=text.len()).filter(|&i| !p.icase || p.charset.is_boundary(text, i));
    let mut boundaries = p
        .charset
        .unit_indices(&text[from..])
        .map(|(i, _)| from + i)
        .chain(std::iter::once(text.len()));
    while let Some(start) = if filter {
        starts.next()
    } else if p.fragments {
        byte_starts.next()
    } else {
        boundaries.next()
    } {
        if repeats != 0 {
            let Some(bytes) = text[start..].get(..=repeats) else {
                break;
            };
            if bytes[0].is_ascii() && bytes[1..].iter().any(|&b| b != bytes[0]) {
                continue;
            }
        }
        let mut best: Option<Slots> = None;
        #[cfg(test)]
        TRIES.set(TRIES.get() + 1);
        stack.push(Step::Try(0, start));
        while let Some(step) = stack.pop() {
            let (mut pc, mut pos) = match step {
                Step::RestoreSlot(i, old) => {
                    work[i] = old;
                    continue;
                }
                Step::Try(pc, pos) => (pc, pos),
                Step::Exit(pc, index, min) => {
                    let exits = candidates.exits[pc as usize].as_ref().unwrap();
                    if exits.get(index + 1).is_some_and(|span| span.end >= min) {
                        stack.push(Step::Exit(pc, index + 1, min));
                    }
                    (pc, exits[index].end)
                }
            };
            loop {
                charge(&mut steps)?;
                if stack.len() > 1 << 19 {
                    return Err(Error::Limit);
                }
                let inst = p.insts[pc as usize];
                if let Some(first) = live.as_deref_mut() {
                    if pos == text.len() {
                        *first = (*first).min(start);
                    }
                }
                match inst {
                    Inst::Match => {
                        if live.is_some() && start == pos {
                            break;
                        }
                        if any {
                            return Ok(Some(public(p, work)));
                        }
                        // The first of the longest ways.
                        if best.as_ref().is_none_or(|old| work[1] > old[1]) {
                            best = Some(work.clone());
                        }
                        break;
                    }
                    Inst::Jmp(a) => {
                        pc = a;
                        continue;
                    }
                    // The end of a round, of a kind that can have no text. Such a round
                    // is the last one.
                    Inst::Split(a, b) if a <= pc => {
                        let start = match p.insts[a as usize] {
                            Inst::Save(k) => k,
                            _ => match p.insts[a as usize + 1] {
                                Inst::Save(k) => k,
                                _ => unreachable!(),
                            },
                        };
                        pc = if work[start as usize] == pos { b } else { a };
                        continue;
                    }
                    Inst::Split(a, b) => {
                        if let Some(exits) = candidates.exits[b as usize]
                            .as_ref()
                            .filter(|_| b == pc + 3)
                        {
                            let index = exits.partition_point(|span| span.start > pos);
                            if exits.get(index).is_some_and(|span| span.end >= pos) {
                                stack.push(Step::Exit(b, index, pos));
                            }
                            break;
                        }
                        stack.push(Step::Try(b, pos));
                        pc = a;
                        continue;
                    }
                    Inst::Save(_) | Inst::Reset(_) => {
                        mark(p, inst, &mut work, pos, |i, old| {
                            stack.push(Step::RestoreSlot(i, old));
                        });
                    }
                    Inst::Assert(a) => {
                        if !Context::at(text, pos, p).holds(a, p.newline, edges) {
                            break;
                        }
                    }
                    Inst::Backref(n) => {
                        let Some(end) = reference(
                            p,
                            text,
                            pos,
                            &work,
                            n as usize,
                            &mut steps,
                            live.as_deref_mut(),
                        )?
                        else {
                            break;
                        };
                        pos = end;
                    }
                    Inst::Rune(bu_bytes::Unit::Invalid(b)) if p.fragments => {
                        if text.get(pos) != Some(&b) {
                            break;
                        }
                        pos += 1;
                    }
                    _ if text.get(pos).is_some_and(u8::is_ascii) => {
                        if p.takes_ascii(pc) >> text[pos] & 1 == 0 {
                            break;
                        }
                        pos += 1;
                    }
                    _ => {
                        let next = p.charset.units(&text[pos..]).next();
                        let Some(c) = next.filter(|&c| p.takes(inst, c)) else {
                            break;
                        };
                        pos += c.width();
                    }
                }
                pc += 1;
            }
        }
        if let Some(slots) = best {
            return Ok(Some(public(p, slots)));
        }
        if anchored {
            break;
        }
    }
    Ok(None)
}
