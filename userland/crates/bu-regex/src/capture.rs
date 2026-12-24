//! Capture slots and back-reference execution derived from Breenix libc
//! regex/exec.rs. Only a back-reference needs to explore losing histories.
use super::{dfa, Captures, Context, Error, Inst, Prog};
use std::{
    cmp::Ordering,
    collections::{BTreeMap, HashMap, VecDeque},
};

const NONE: usize = usize::MAX;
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
    assert_eq!(folded.find("kK"), Ok(Some(0..4)));
}

fn blank(p: &Prog) -> Slots {
    vec![NONE; 2 * (p.nsub + 1)]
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
            let expected = backtrack(&p, text.as_bytes(), 0, false, false, (true, true)).unwrap();
            assert_eq!(
                dfa::find(&p, text.as_bytes(), 0, (true, true)),
                expected.as_ref().and_then(|caps| caps[0].clone()),
                "{pattern} {text:?}"
            );
            assert_eq!(
                search(&p, text.as_bytes(), 0, false, (true, true)).unwrap(),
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
                search(&p, text.as_bytes(), 0, false, (true, true)).unwrap(),
                backtrack(&p, text.as_bytes(), 0, false, false, (true, true)).unwrap(),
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

fn update(inst: Inst, slots: &mut [usize], pos: usize) {
    match inst {
        Inst::Clear(a, b) => slots[2 * a as usize..2 * b as usize].fill(NONE),
        Inst::Save(k) => slots[k as usize] = pos,
        _ => unreachable!(),
    }
}

// Both histories are at the same position. An open group extends to here.
fn better(p: &Prog, text: &[u8], pos: usize, new: &[usize], old: &[usize], gnu: bool) -> bool {
    let length = |s: &[usize], i: usize| {
        let start = s[i];
        (start != NONE).then(|| p.charset.units(&text[start..s[i + 1].min(pos)]).count())
    };
    if new[1] != old[1] {
        return new[1] > old[1];
    }
    if !gnu {
        for i in (2..2 * (p.nsub + 1)).step_by(2) {
            if new[i..i + 2] == old[i..i + 2] {
                continue;
            }
            match length(new, i).cmp(&length(old, i)) {
                Ordering::Equal => {}
                Ordering::Greater => return true,
                Ordering::Less => return false,
            }
        }
    }
    false
}

pub(super) fn search(
    p: &Prog,
    text: &[u8],
    from: usize,
    gnu: bool,
    edges: (bool, bool),
) -> Result<Option<Captures>, Error> {
    if from > text.len() || !p.fragments && !p.charset.is_boundary(text, from) {
        return Err(Error::Offset);
    }
    if p.backrefs {
        return backtrack(p, text, from, gnu, !p.fragments, edges);
    }
    let Some(span) = dfa::find(p, text, from, edges) else {
        return Ok(None);
    };
    if p.nsub == 0 {
        return Ok(Some(vec![Some(span)]));
    }
    // The DFA fixes the span. Replay only this region with capture registers.
    let mut current = VecDeque::from([(0u32, blank(p))]);
    let mut best: Option<Slots> = None;
    let mut pos = span.start;
    loop {
        let cx = Context::at(text, pos, p);
        let mut next = VecDeque::new();
        let mut seen = HashMap::<u32, Slots>::new();
        // Breadth-first relaxation coalesces histories at each depth.
        // A simple epsilon path visits at most m PCs. A nullable loop
        // can additionally participate once without consuming input.
        // GNU ties instead follow ordered split edges depth first.
        let mut queued = BTreeMap::new();
        let mut rounds = 0;
        while !current.is_empty() || !queued.is_empty() {
            if current.is_empty() {
                rounds += 1;
                if rounds > 2 * p.insts.len() {
                    return Err(Error::Limit);
                }
                current.extend(std::mem::take(&mut queued));
            }
            let (pc, mut slots) = current.pop_front().unwrap();
            if let Some(old) = seen.get(&pc) {
                if gnu || !better(p, text, pos, &slots, old, gnu) {
                    continue;
                }
            }
            seen.insert(pc, slots.clone());
            let mut push = |target, s: Slots| {
                if gnu {
                    current.push_front((target, s));
                } else {
                    let old = queued.entry(target).or_insert_with(|| s.clone());
                    if better(p, text, pos, &s, old, gnu) {
                        *old = s;
                    }
                }
            };
            match p.insts[pc as usize] {
                Inst::Match => {
                    if best
                        .as_ref()
                        .is_none_or(|old| better(p, text, pos, &slots, old, gnu))
                    {
                        best = Some(slots);
                    }
                }
                Inst::Split(a, b) => {
                    push(b, slots.clone());
                    push(a, slots);
                }
                Inst::Jmp(a) => push(a, slots),
                inst @ (Inst::Clear(..) | Inst::Save(_)) => {
                    update(inst, &mut slots, pos);
                    push(pc + 1, slots);
                }
                Inst::Assert(a) => {
                    if cx.holds(a, p.newline, edges) {
                        push(pc + 1, slots);
                    }
                }
                inst => {
                    if pos < span.end && cx.next.is_some_and(|c| p.takes(inst, c)) {
                        next.push_back((pc + 1, slots));
                    }
                }
            }
        }
        if pos == span.end || next.is_empty() {
            break;
        }
        current = next;
        pos += cx.next.unwrap().width();
    }
    Ok(Some(public(p, best.ok_or(Error::Pattern)?)))
}

pub(super) fn charge(steps: &mut usize) -> Result<(), Error> {
    *steps += 1;
    if *steps > 50_000_000 {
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
    RestoreLoop(u32, usize),
    RestoreSlot(usize, usize),
}

// Iterative undo stack, with a progress guard for potentially empty loops.
// Exhaustion is an error even if a shorter match was already found.
fn backtrack(
    p: &Prog,
    text: &[u8],
    from: usize,
    gnu: bool,
    filter: bool,
    edges: (bool, bool),
) -> Result<Option<Captures>, Error> {
    paths(p, text, from, gnu, filter, None, edges, false)
}

/// Whether P, which has back-references, matches in TEXT. This ends at the
/// first match, where finding its span and groups compares all others to it.
pub(super) fn is_match(p: &Prog, text: &[u8]) -> Result<bool, Error> {
    let found = paths(p, text, 0, false, !p.fragments, None, (true, true), true)?;
    Ok(found.is_some())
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
        false,
        Some(&mut live),
        (true, true),
        false,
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
        [Inst::Save(0), Inst::Clear(..), Inst::Save(2), Inst::Rune(_)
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
    gnu: bool,
    filter: bool,
    mut live: Option<&mut usize>,
    edges: (bool, bool),
    any: bool,
) -> Result<Option<Captures>, Error> {
    let mut work = blank(p);
    let mut last = vec![NONE; p.insts.len()];
    let mut stack = Vec::new();
    let mut steps = 0;
    // Without a loop, each path has a pattern-bounded reach. Try starts
    // lazily so an early match never pays for the rest of the record.
    // Only unbounded repeats emit backward jumps.
    let filter = filter
        && p.insts
            .iter()
            .enumerate()
            .any(|(pc, inst)| matches!(inst, Inst::Jmp(to) if *to as usize <= pc));
    let candidates = if filter {
        super::candidates::search(p, text, from, &mut steps, edges)?
    } else {
        super::candidates::Candidates {
            starts: Vec::new(),
            exits: vec![None; p.insts.len()],
        }
    };
    let mut starts = candidates.starts.into_iter().rev();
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
                Step::RestoreLoop(i, old) => {
                    last[i as usize] = old;
                    continue;
                }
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
                        if best
                            .as_ref()
                            .is_none_or(|old| better(p, text, pos.max(old[1]), &work, old, gnu))
                        {
                            best = Some(work.clone());
                        }
                        break;
                    }
                    Inst::Jmp(a) => {
                        // A star over one consuming atom must advance on
                        // every trip. Only its exit needs an undo entry.
                        let consuming = pc == a + 2
                            && matches!(
                                p.insts[a as usize + 1],
                                Inst::Rune(_)
                                    | Inst::Bracket(_)
                                    | Inst::Word(_)
                                    | Inst::Space(_)
                                    | Inst::Any
                                    | Inst::AnyButNewline
                            );
                        if a <= pc && !consuming {
                            let prev = &mut last[pc as usize];
                            if *prev == pos {
                                break;
                            }
                            stack.push(Step::RestoreLoop(pc, *prev));
                            *prev = pos;
                        }
                        pc = a;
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
                    Inst::Clear(..) | Inst::Save(_) => {
                        let range = match inst {
                            Inst::Clear(a, b) => 2 * a as usize..2 * b as usize,
                            Inst::Save(k) => k as usize..k as usize + 1,
                            _ => unreachable!(),
                        };
                        for i in range {
                            stack.push(Step::RestoreSlot(i, work[i]));
                        }
                        update(inst, &mut work, pos);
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
    }
    Ok(None)
}
