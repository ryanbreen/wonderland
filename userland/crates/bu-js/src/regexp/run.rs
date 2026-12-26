//! The machine for patterns.
use super::{Inst, Program, Test};
use crate::{
    string::{pair, JsStr},
    unicode::canonical,
};

/// Why a search ended before it knew.
#[derive(Debug, PartialEq)]
pub enum Stop {
    /// The caller said so.
    Time,
    Memory,
}
const NONE: usize = usize::MAX;
/// Choices that a search can keep, of 24 bytes each.
const MOST: usize = 1 << 23;
/// Steps between two questions whether to go on.
const STEPS: u32 = 50_000;

/// What to do when the way ahead fails, the latest first.
enum Choice {
    Go {
        pc: u32,
        at: usize,
    },
    Register {
        no: u32,
        old: usize,
    },
    /// Give back one more character of those that a greedy loop took, down to `least`.
    Less {
        pc: u32,
        least: usize,
        at: usize,
    },
    /// Take one more character, if that is allowed as often still.
    More {
        pc: u32,
        left: u32,
        at: usize,
    },
}

trait Units {
    fn len(&self) -> usize;
    fn unit(&self, i: usize) -> u32;
    const WIDE: bool;
}
impl Units for [u8] {
    #[inline(always)]
    fn len(&self) -> usize {
        self.len()
    }
    #[inline(always)]
    fn unit(&self, i: usize) -> u32 {
        self[i].into()
    }
    const WIDE: bool = false;
}
impl Units for [u16] {
    #[inline(always)]
    fn len(&self) -> usize {
        self.len()
    }
    #[inline(always)]
    fn unit(&self, i: usize) -> u32 {
        self[i].into()
    }
    const WIDE: bool = true;
}

struct Machine<'a, T: Units + ?Sized> {
    p: &'a Program,
    text: &'a T,
    registers: Vec<usize>,
    choices: Vec<Choice>,
    steps: u32,
    go_on: &'a mut dyn FnMut() -> bool,
}

impl Program {
    /// Search from a place on, or only there. The result has two places for the whole and
    /// for each group, which are `usize::MAX` for one that took no part.
    pub fn exec(
        &self,
        text: &JsStr,
        start: usize,
        only_there: bool,
        go_on: &mut dyn FnMut() -> bool,
    ) -> Result<Option<Vec<usize>>, Stop> {
        match text {
            JsStr::L(t) => search(self, &t[..], start, only_there, go_on),
            JsStr::W(t) => search(self, &t[..], start, only_there, go_on),
        }
    }
}

fn search<T: Units + ?Sized>(
    p: &Program,
    text: &T,
    start: usize,
    only_there: bool,
    go_on: &mut dyn FnMut() -> bool,
) -> Result<Option<Vec<usize>>, Stop> {
    let mut m = Machine {
        p,
        text,
        registers: vec![NONE; p.registers],
        choices: vec![],
        steps: STEPS,
        go_on,
    };
    let len = text.len();
    let mut at = start;
    // A place inside a character counts as the place before it.
    let mut from = at;
    if p.flags.unicode && T::WIDE && at > 0 && at < len {
        let both = (text.unit(at - 1), text.unit(at));
        if matches!(both, (0xD800..0xDC00, 0xDC00..0xE000)) {
            from = at - 1;
        }
    }
    while at <= len {
        let fits = match &p.first {
            Some(first) => m.next(from).is_some_and(|(c, _)| first.has(c)),
            None => true,
        };
        if fits {
            if let Some(end) = m.run(0, from)? {
                let mut out = vec![at, end];
                out.extend_from_slice(&m.registers[..p.names.len() * 2]);
                return Ok(Some(out));
            }
        }
        // Further on, `^` without the flag `m` finds nothing.
        if only_there || p.anchored {
            break;
        }
        at = match m.next(from) {
            Some((_, next)) => next,
            None => len + 1,
        };
        from = at;
    }
    Ok(None)
}

impl<T: Units + ?Sized> Machine<'_, T> {
    /// The character ahead, and the place after it.
    #[inline(always)]
    fn next(&self, at: usize) -> Option<(u32, usize)> {
        if at >= self.text.len() {
            return None;
        }
        let c = self.text.unit(at);
        if T::WIDE
            && self.p.flags.unicode
            && (0xD800..0xDC00).contains(&c)
            && at + 1 < self.text.len()
        {
            let low = self.text.unit(at + 1);
            if (0xDC00..0xE000).contains(&low) {
                return Some((pair(c as u16, low as u16), at + 2));
            }
        }
        Some((c, at + 1))
    }
    /// The character behind, and the place before it.
    #[inline(always)]
    fn previous(&self, at: usize) -> Option<(u32, usize)> {
        if at == 0 {
            return None;
        }
        let c = self.text.unit(at - 1);
        if T::WIDE && self.p.flags.unicode && (0xDC00..0xE000).contains(&c) && at > 1 {
            let high = self.text.unit(at - 2);
            if (0xD800..0xDC00).contains(&high) {
                return Some((pair(high as u16, c as u16), at - 2));
            }
        }
        Some((c, at - 1))
    }
    #[inline(always)]
    fn take(&self, test: &Test, at: usize, back: bool) -> Option<usize> {
        let (c, next) = if back {
            self.previous(at)?
        } else {
            self.next(at)?
        };
        test.has(c).then_some(next)
    }
    #[inline(always)]
    fn set(&mut self, no: u32, value: usize) {
        let old = std::mem::replace(&mut self.registers[no as usize], value);
        self.choices.push(Choice::Register { no, old });
    }
    fn is_word(&self, set: &super::CharSet, c: Option<(u32, usize)>) -> bool {
        c.is_some_and(|(c, _)| set.has(c))
    }
    /// The text of a group once more.
    fn same(&self, groups: &[u32], ignore_case: bool, back: bool, at: usize) -> Option<usize> {
        let place = |g: &u32| {
            let i = (*g as usize - 1) * 2;
            (self.registers[i] != NONE).then(|| (self.registers[i], self.registers[i + 1]))
        };
        let Some((start, end)) = groups.iter().find_map(place) else {
            return Some(at);
        };
        let len = end - start;
        let to = if back { at.checked_sub(len)? } else { at + len };
        if to > self.text.len() {
            return None;
        }
        let from = at.min(to);
        let unicode = self.p.flags.unicode;
        // With `u`, half a character is not the same as the whole.
        if unicode && len > 0 && to > 0 && to < self.text.len() {
            let (a, b) = (self.text.unit(to - 1), self.text.unit(to));
            if (0xD800..0xDC00).contains(&a) && (0xDC00..0xE000).contains(&b) {
                return None;
            }
        }
        if !ignore_case {
            let same = (0..len).all(|i| self.text.unit(start + i) == self.text.unit(from + i));
            return same.then_some(to);
        }
        // With `u`, characters that differ by case have the same number of units.
        let (mut i, mut j) = (start, from);
        while i < end {
            let ((a, next), (b, other)) = (self.next(i)?, self.next(j)?);
            if a != b && canonical(a, unicode) != canonical(b, unicode) {
                return None;
            }
            (i, j) = (next, other);
        }
        (j == from + len).then_some(to)
    }

    /// Run from an instruction on, up to `Done`. When it fails, all is as it was.
    fn run(&mut self, start: u32, start_at: usize) -> Result<Option<usize>, Stop> {
        let bottom = self.choices.len();
        let mut pc = start as usize;
        let mut at = start_at;
        let p = self.p;
        loop {
            self.steps -= 1;
            if self.steps == 0 {
                self.steps = STEPS;
                if !(self.go_on)() {
                    return Err(Stop::Time);
                }
                if self.choices.len() > MOST {
                    return Err(Stop::Memory);
                }
            }
            let ok = match &p.code[pc] {
                Inst::One(test, back) => match self.take(test, at, *back) {
                    Some(next) => {
                        at = next;
                        pc += 1;
                        true
                    }
                    None => false,
                },
                Inst::Text(units) => {
                    let end = at + units.len();
                    let same = |(i, u): (usize, &u16)| self.text.unit(at + i) == u32::from(*u);
                    let ok = end <= self.text.len() && units.iter().enumerate().all(same);
                    at = end;
                    pc += 1;
                    ok
                }
                Inst::Many {
                    test,
                    min,
                    max,
                    greedy,
                    back,
                } => {
                    let mut count = 0;
                    let mut least = at;
                    let mut now = at;
                    while count < if *greedy { *max } else { *min } {
                        let Some(next) = self.take(test, now, *back) else {
                            break;
                        };
                        now = next;
                        count += 1;
                        if count == *min {
                            least = now;
                        }
                    }
                    // A long run counts as many steps.
                    self.steps = self.steps.saturating_sub(count / 8).max(1);
                    let ok = count >= *min;
                    if ok {
                        if *greedy && now != least {
                            self.choices.push(Choice::Less {
                                pc: pc as u32,
                                least,
                                at: now,
                            });
                        } else if !*greedy && count < *max {
                            self.choices.push(Choice::More {
                                pc: pc as u32,
                                left: match *max {
                                    u32::MAX => u32::MAX,
                                    max => max - count,
                                },
                                at: now,
                            });
                        }
                    }
                    at = now;
                    pc += 1;
                    ok
                }
                Inst::Start(lines) => {
                    pc += 1;
                    at == 0 || *lines && is_end(self.text.unit(at - 1))
                }
                Inst::End(lines) => {
                    pc += 1;
                    at == self.text.len() || *lines && is_end(self.text.unit(at))
                }
                Inst::Word(negative, set) => {
                    pc += 1;
                    let before = self.is_word(set, self.previous(at));
                    let after = self.is_word(set, self.next(at));
                    (before != after) != *negative
                }
                Inst::Mark(no) => {
                    self.set(*no, at);
                    pc += 1;
                    true
                }
                Inst::Close { mark, group, back } => {
                    let from = self.registers[*mark as usize];
                    let (from, to) = if *back { (at, from) } else { (from, at) };
                    let no = (group - 1) * 2;
                    self.set(no, from);
                    self.set(no + 1, to);
                    pc += 1;
                    true
                }
                Inst::Clear(from, to) => {
                    for no in (from - 1) * 2..(to - 1) * 2 {
                        if self.registers[no as usize] != NONE {
                            self.set(no, NONE);
                        }
                    }
                    pc += 1;
                    true
                }
                Inst::Fork(to) => {
                    self.choices.push(Choice::Go { pc: *to, at });
                    pc += 1;
                    true
                }
                Inst::ForkTo(to) => {
                    self.choices.push(Choice::Go {
                        pc: pc as u32 + 1,
                        at,
                    });
                    pc = *to as usize;
                    true
                }
                Inst::Jump(to) => {
                    pc = *to as usize;
                    true
                }
                Inst::Zero(no) => {
                    self.set(*no, 0);
                    pc += 1;
                    true
                }
                Inst::Loop {
                    count,
                    min,
                    max,
                    greedy,
                    exit,
                } => {
                    let done = self.registers[*count as usize];
                    let body = pc + 1;
                    pc = if done < *min as usize {
                        body
                    } else if *max != u32::MAX && done >= *max as usize {
                        *exit as usize
                    } else {
                        let (first, second) = if *greedy {
                            (body, *exit as usize)
                        } else {
                            (*exit as usize, body)
                        };
                        self.choices.push(Choice::Go {
                            pc: second as u32,
                            at,
                        });
                        first
                    };
                    true
                }
                Inst::Again {
                    count,
                    mark,
                    min,
                    head,
                } => {
                    let done = self.registers[*count as usize];
                    let empty = self.registers[*mark as usize] == at;
                    if empty && done >= *min as usize {
                        false
                    } else {
                        // An empty turn can be followed by one that is not, but there are
                        // no more of those than units, and the empty ones are all the same.
                        let least = (*min as usize).saturating_sub(self.text.len());
                        let next = if empty { least.max(done + 1) } else { done + 1 };
                        self.set(*count, next);
                        pc = *head as usize;
                        true
                    }
                }
                Inst::Same {
                    groups,
                    ignore_case,
                    back,
                } => match self.same(groups, *ignore_case, *back, at) {
                    Some(next) => {
                        at = next;
                        pc += 1;
                        true
                    }
                    None => false,
                },
                Inst::Look { negative, end } => {
                    let before = self.choices.len();
                    let found = self.run(pc as u32 + 1, at)?.is_some();
                    if found && *negative {
                        self.undo(before);
                    } else if found {
                        // What it found stays, but there is no way back into it.
                        let mut i = before;
                        for j in before..self.choices.len() {
                            if matches!(self.choices[j], Choice::Register { .. }) {
                                self.choices.swap(i, j);
                                i += 1;
                            }
                        }
                        self.choices.truncate(i);
                    }
                    pc = *end as usize;
                    found != *negative
                }
                Inst::Done => return Ok(Some(at)),
            };
            if ok {
                continue;
            }
            // Go back to the last choice.
            loop {
                if self.choices.len() == bottom {
                    return Ok(None);
                }
                match self.choices.pop() {
                    Some(Choice::Register { no, old }) => self.registers[no as usize] = old,
                    Some(Choice::Go { pc: to, at: there }) => {
                        pc = to as usize;
                        at = there;
                        break;
                    }
                    Some(Choice::Less {
                        pc: of,
                        least,
                        at: there,
                    }) => {
                        let Inst::Many { back, .. } = &p.code[of as usize] else {
                            continue;
                        };
                        let step = if *back {
                            self.next(there)
                        } else {
                            self.previous(there)
                        };
                        let Some((_, there)) = step else { continue };
                        if there != least {
                            self.choices.push(Choice::Less {
                                pc: of,
                                least,
                                at: there,
                            });
                        }
                        at = there;
                        pc = of as usize + 1;
                        break;
                    }
                    Some(Choice::More {
                        pc: of,
                        left,
                        at: there,
                    }) => {
                        let Inst::Many { test, back, .. } = &p.code[of as usize] else {
                            continue;
                        };
                        let Some(next) = self.take(test, there, *back) else {
                            continue;
                        };
                        let left = if left == u32::MAX { left } else { left - 1 };
                        if left > 0 {
                            self.choices.push(Choice::More {
                                pc: of,
                                left,
                                at: next,
                            });
                        }
                        at = next;
                        pc = of as usize + 1;
                        break;
                    }
                    None => return Ok(None),
                }
            }
        }
    }
    fn undo(&mut self, to: usize) {
        while self.choices.len() > to {
            if let Some(Choice::Register { no, old }) = self.choices.pop() {
                self.registers[no as usize] = old;
            }
        }
    }
}
fn is_end(c: u32) -> bool {
    matches!(c, 10 | 13 | 0x2028 | 0x2029)
}
