//! The token loop for the middle of a packet. One test per token covers
//! the input, the history, the declared size, and the step limit, so the
//! bit loops run on local state. Window::run handles the edges.
use super::*;
use std::hint::select_unpredictable;

// A token codes at most 22 modelled bits at under 6.1 bits each (the
// estimates stay within 31..=2017 of 2048) and 26 direct bits, below
// 21 bytes with the pending normalization.
const LOOKAHEAD: usize = 32;
// Matches are copied in whole words past their end.
const WORD: usize = 16;
pub(super) const ROOM: usize = MAX_LEN + WORD;

// Pavlov, "State Machine", after a literal.
const LITERAL: [usize; 12] = [0, 0, 0, 0, 1, 2, 3, 4, 5, 6, 4, 5];

struct Coder<'a> {
    data: &'a [u8],
    at: usize,
    range: u32,
    code: u32,
}
impl Coder<'_> {
    #[inline(always)]
    fn normalize(&mut self) {
        if self.range < TOP {
            self.range <<= 8;
            self.code = self.code << 8 | u32::from(self.data[self.at]);
            self.at += 1;
        }
    }
    // A shifted range has at most 21 bits and an estimate at most 11.
    #[inline(always)]
    fn bound(&mut self, p: u16) -> u32 {
        self.normalize();
        (self.range >> 11).wrapping_mul(u32::from(p))
    }
    /// A decision the caller branches on.
    #[inline(always)]
    fn flag(&mut self, p: &mut u16) -> bool {
        let bound = self.bound(*p);
        if self.code < bound {
            self.range = bound;
            *p += (TOTAL as u16).wrapping_sub(*p) >> 5;
            false
        } else {
            self.range = self.range.wrapping_sub(bound);
            self.code = self.code.wrapping_sub(bound);
            *p = p.wrapping_sub(*p >> 5);
            true
        }
    }
    /// A tree decision. These are close to random, so select the results.
    #[inline(always)]
    fn decide(&mut self, p: u16) -> (bool, u16) {
        let bound = self.bound(p);
        let (rest, below) = self.code.overflowing_sub(bound);
        self.range = select_unpredictable(below, bound, self.range.wrapping_sub(bound));
        self.code = select_unpredictable(below, self.code, rest);
        let p = i32::from(p);
        let target = i32::from(below).wrapping_neg() & (31 - TOTAL as i32);
        (!below, p.wrapping_sub(p.wrapping_add(target) >> 5) as u16)
    }
    // Each decision waits for the estimate that the one before it leads to. So both that it
    // can lead to are read while it is made, and it takes one of them.
    #[inline(always)]
    fn tree<const WIDTH: usize>(&mut self, t: &mut [u16]) -> usize {
        let t = &mut t[..1 << WIDTH];
        let mask = (1 << WIDTH) - 1;
        let mut node = 1;
        let mut p = t[1];
        for _ in 0..WIDTH {
            let next = node << 1;
            // Behind the last decision these are any two.
            let (zero, one) = (t[next & mask], t[(next + 1) & mask]);
            let (up, new) = self.decide(p);
            t[node & mask] = new;
            p = select_unpredictable(up, one, zero);
            node = next | usize::from(up);
        }
        node - (1 << WIDTH)
    }
    #[inline(always)]
    fn reverse<const SIZE: usize>(&mut self, t: &mut [u16; SIZE], width: usize) -> usize {
        let mask = SIZE - 1;
        let mut node = 1;
        let mut p = t[1];
        let mut value = 0;
        for i in 0..width {
            let next = node << 1;
            let (zero, one) = (t[next & mask], t[(next + 1) & mask]);
            let (up, new) = self.decide(p);
            t[node & mask] = new;
            p = select_unpredictable(up, one, zero);
            node = next | usize::from(up);
            value |= usize::from(up) << i;
        }
        value
    }
    // Literals after a match code the predicted byte's prefix in the
    // upper two tables until the first bit that differs.
    #[inline(always)]
    fn matched(&mut self, t: &mut [u16; 768], predict: u8) -> usize {
        // The byte's bits follow a zero, for a look past the last one.
        let bits = usize::from(predict) << 1;
        let table = |i: usize| (1 + (bits >> i & 1)) << 8;
        let mut node = 1;
        let mut place = table(8) + 1;
        let mut p = t[place];
        for i in (1..=8).rev() {
            let expected = bits >> i & 1;
            // The same table or its neighbour as long as the bits agree, and then the first.
            let same = if place > 255 { table(i - 1) } else { 0 };
            let next = node << 1;
            let (yes, no) = (
                same + ((next + expected) & 255),
                (next + (expected ^ 1)) & 255,
            );
            let (ours, others) = (t[yes], t[no]);
            let (up, new) = self.decide(p);
            t[place] = new;
            let agree = usize::from(up) == expected;
            p = select_unpredictable(agree, ours, others);
            place = select_unpredictable(agree, yes, no);
            node = next | usize::from(up);
        }
        node - 256
    }
    #[inline(always)]
    fn length(&mut self, l: &mut Length, p: usize) -> usize {
        if !self.flag(&mut l.choice[0]) {
            2 + self.tree::<3>(&mut l.small[0][p])
        } else if !self.flag(&mut l.choice[1]) {
            10 + self.tree::<3>(&mut l.small[1][p])
        } else {
            18 + self.tree::<8>(&mut l.high)
        }
    }
    // Reject an odd final code in a direct split.
    #[inline(always)]
    fn direct(&mut self, mut width: usize) -> Option<usize> {
        let mut value = 0;
        while width != 0 {
            if self.range < TOP {
                // This clears the low eight bits, so the halvings up to
                // the next normalization are exact and equal one shift.
                self.normalize();
                let n = width.min(8 - self.range.leading_zeros() as usize);
                self.range >>= n;
                value = value << n | (self.code / self.range) as usize;
                self.code %= self.range;
                width -= n;
            } else {
                self.range >>= 1;
                let one = self.code >= self.range;
                self.code -= select_unpredictable(one, self.range, 0);
                value = value << 1 | usize::from(one);
                width -= 1;
                if self.code >= self.range {
                    return None;
                }
            }
        }
        Some(value)
    }
}

/// Why a burst returned.
pub(super) enum Stop {
    /// Continue with a checked token.
    Edge,
    End,
}

#[inline(always)]
fn copy(h: &mut [u8], at: usize, d: usize, n: usize) {
    // h[at + n..] holds only bytes beyond the reach of any distance.
    let mut step = d;
    let mut k = 0;
    if d < WORD {
        // Repeat a short period until it spans a word.
        step = d * WORD.div_ceil(d);
        while k < n.min(step) {
            h[at + k] = h[at + k - d];
            k += 1;
        }
    }
    while k < n {
        let word: [u8; WORD] = h[at + k - step..][..WORD].try_into().unwrap();
        h[at + k..][..WORD].copy_from_slice(&word);
        k += WORD;
    }
}

impl<W: Write> Window<'_, W> {
    #[inline(never)]
    pub(super) fn burst<R: Read>(
        &mut self,
        rc: &mut Range<'_, '_, R>,
        model: &mut Model,
        state: &mut State,
        left: &mut u64,
    ) -> Result<Stop> {
        if *left == 0 {
            return Ok(Stop::Edge);
        }
        self.reserve(ROOM)?;
        let input = &mut *rc.input;
        let data = input.r.buffer();
        // The last token of a damaged packet can read past the end of the packet, but not
        // past what is in the buffer.
        let packed = input.end.saturating_sub(input.pos);
        let first = self.at;
        // Where the declared size ends. A longer match is damage.
        let whole = first.saturating_add(usize::try_from(*left).unwrap_or(usize::MAX));
        let stop = (self.history.len().saturating_sub(ROOM))
            .min(self.done + self.piece)
            .min(whole);
        let most = (stop.saturating_sub(first) + MAX_LEN + data.len()) as u64;
        if first >= stop
            || data.len() <= LOOKAHEAD
            || input.meter.limit - input.meter.steps.min(input.meter.limit) < most
        {
            return Ok(Stop::Edge);
        }
        let last = (data.len() - LOOKAHEAD).min(packed);
        let mut c = Coder {
            data,
            at: 0,
            range: rc.range,
            code: rc.code,
        };
        let h = self.history.as_mut_slice();
        let mut at = first;
        let bias = self.pos.wrapping_sub(first);
        let mut prev = match (self.pos, first) {
            (0, _) => 0,
            (_, 0) => h[h.len() - 1],
            _ => h[first - 1],
        };
        let State { mut kind, mut reps } = *state;
        let mut result = Ok(Stop::Edge);
        while at < stop && c.at < last {
            let pos = at.wrapping_add(bias);
            let p = pos & model.pb_mask & 15;
            if !c.flag(&mut model.is_match[kind][p]) {
                let ctx = (pos & model.lp_mask) << model.lc | usize::from(prev) >> (8 - model.lc);
                let table = &mut model.lit[ctx];
                prev = if kind < 7 {
                    c.tree::<8>(table)
                } else {
                    let d = reps[0];
                    c.matched(table, h[if d <= at { at - d } else { at + h.len() - d }])
                } as u8;
                h[at] = prev;
                at += 1;
                kind = LITERAL[kind];
                continue;
            }
            let matched = kind >= 7;
            let n;
            if !c.flag(&mut model.rep[kind][0]) {
                n = c.length(&mut model.lengths[0], p);
                let slot = c.tree::<6>(&mut model.slots[(n - 2).min(3)]);
                let mut d = slot;
                if slot >= 4 {
                    let width = slot / 2 - 1;
                    d = (2 + slot % 2) << width;
                    if slot < 14 {
                        d += c.reverse(&mut model.near[slot - 4], width);
                    } else {
                        let Some(high) = c.direct(width - 4) else {
                            result = Err(error(BAD));
                            break;
                        };
                        d |= high << 4;
                        d |= c.reverse(&mut model.align, 4);
                    }
                }
                if d == u32::MAX as usize {
                    result = Ok(Stop::End);
                    break;
                }
                reps = [d + 1, reps[0], reps[1], reps[2]];
                kind = if matched { 10 } else { 7 };
            } else {
                if !c.flag(&mut model.rep[kind][1]) {
                    if !c.flag(&mut model.long[kind][p]) {
                        n = 1;
                    } else {
                        n = c.length(&mut model.lengths[1], p);
                    }
                } else {
                    if !c.flag(&mut model.rep[kind][2]) {
                        reps = [reps[1], reps[0], reps[2], reps[3]];
                    } else if !c.flag(&mut model.rep[kind][3]) {
                        reps = [reps[2], reps[0], reps[1], reps[3]];
                    } else {
                        reps = [reps[3], reps[0], reps[1], reps[2]];
                    }
                    n = c.length(&mut model.lengths[1], p);
                }
                kind = match (matched, n) {
                    (true, _) => 11,
                    (_, 1) => 9,
                    _ => 8,
                };
            }
            let d = reps[0];
            if d > pos || d > self.size {
                input.meter.steps += n as u64;
                result = Err(error(BAD));
                break;
            }
            if d <= at {
                copy(h, at, d, n);
            } else {
                let mut from = at + h.len() - d;
                for k in at..at + n {
                    h[k] = h[from];
                    from = if from + 1 == h.len() { 0 } else { from + 1 };
                }
            }
            if n > whole - at {
                at = whole;
                result = Err(error(BAD));
                break;
            }
            at += n;
            prev = h[at - 1];
        }
        if c.at > packed {
            result = Err(error(BAD));
        }
        let (used, made) = (c.at, at - first);
        rc.range = c.range;
        rc.code = c.code;
        *state = State { kind, reps };
        *left -= made as u64;
        let input = &mut *rc.input;
        input.meter.steps += (used + made) as u64;
        input.pos += used;
        io::BufRead::consume(&mut input.r, used);
        self.advance(made)?;
        result
    }
}

#[test]
fn direct_distances_agree_with_individual_splits() {
    for width in 2..=26 {
        for range in [TOP / 32, TOP / 2, TOP - 1, TOP, TOP + 1, u32::MAX] {
            for code in [0, range / 2, range - 1] {
                let data = [0xa3, 0xff, 0x08, 0xc1];
                let mut c = Coder {
                    data: &data,
                    at: 0,
                    range,
                    code,
                };
                let value = c.direct(width);
                let mut input = Input {
                    r: BufReader::new(&data[..]),
                    meter: &mut Meter::default(),
                    pos: 0,
                    end: 4,
                };
                let mut rc = Range {
                    input: &mut input,
                    range,
                    code,
                };
                let single = (0..width).try_fold(0, |v, _| rc.split(None, 0).map(|b| v << 1 | b));
                assert_eq!(value, single.ok());
                if value.is_some() {
                    assert_eq!((c.range, c.code, c.at), (rc.range, rc.code, rc.input.pos));
                }
            }
        }
    }
}
