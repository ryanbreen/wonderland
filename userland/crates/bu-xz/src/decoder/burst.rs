//! The token loop for the middle of a packet. One test per token covers
//! the input, the history, the declared size, and the step limit, so the
//! bit loops run on local state. Window::run handles the edges.
use super::*;
use bu_sys::{fetch, Splits};

// A token codes at most 22 modelled bits at under 6.1 bits each (the
// estimates stay within 31..=2017 of 2048) and 26 direct bits, below
// 21 bytes with the pending normalization.
const LOOKAHEAD: usize = 32;
// Matches are copied in whole words past their end.
const WORD: usize = 16;
pub(super) const ROOM: usize = MAX_LEN + WORD;

// Pavlov, "State Machine", after a literal.
const LITERAL: [usize; 12] = [0, 0, 0, 0, 1, 2, 3, 4, 5, 6, 4, 5];

#[inline(always)]
fn length(c: &mut Splits, l: &mut Length, p: usize) -> usize {
    let (first, table) = if !c.flag(&mut l.choice[0]) {
        (2, &mut l.small[0][p & 15])
    } else if !c.flag(&mut l.choice[1]) {
        (10, &mut l.small[1][p & 15])
    } else {
        return 18 + c.tree(&mut l.high);
    };
    first + c.tree(table)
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
    let mut from = if d <= at { at - d } else { at + h.len() - d };
    if d >= WORD && from + n + WORD <= h.len() {
        return words(h, at, from, n);
    }
    let mut k = 0;
    if d > at {
        while k < n {
            h[at + k] = h[from];
            from = if from + 1 == h.len() { 0 } else { from + 1 };
            k += 1;
        }
        return;
    }
    // Repeat a short period until it spans a word.
    let step = d * WORD.div_ceil(d);
    while k < n.min(step) {
        h[at + k] = h[from + k];
        k += 1;
    }
    if k < n {
        words(h, at + k, at + k - step, n - k);
    }
}
#[inline(always)]
fn words(h: &mut [u8], at: usize, from: usize, n: usize) {
    let mut k = 0;
    while k < n {
        let word: [u8; WORD] = h[from + k..][..WORD].try_into().unwrap();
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
        let mut c = Splits::new(data, rc.range, rc.code);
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
        let lc = model.lc.min(8) as u32;
        while at < stop && c.at() < last {
            let pos = at.wrapping_add(bias);
            let p = pos & model.pb_mask & 15;
            if !c.flag(&mut model.is_match[kind][p]) {
                let ctx =
                    (pos & model.lp_mask) << lc | u32::from(prev).wrapping_shr(8 - lc) as usize;
                let table = &mut model.lit[ctx];
                prev = if kind < 7 {
                    c.tree(table.first_chunk_mut::<256>().unwrap())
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
                n = length(&mut c, &mut model.lengths[0], p);
                let slot = c.tree(&mut model.slots[(n - 2).min(3)]);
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
                        // All but the last four bits say well enough where the bytes are.
                        let ring = if d < at { 0 } else { h.len() };
                        fetch(h, at.wrapping_add(ring).wrapping_sub(d + 8));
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
                        n = length(&mut c, &mut model.lengths[1], p);
                    }
                } else {
                    if !c.flag(&mut model.rep[kind][2]) {
                        reps = [reps[1], reps[0], reps[2], reps[3]];
                    } else if !c.flag(&mut model.rep[kind][3]) {
                        reps = [reps[2], reps[0], reps[1], reps[3]];
                    } else {
                        reps = [reps[3], reps[0], reps[1], reps[2]];
                    }
                    n = length(&mut c, &mut model.lengths[1], p);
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
            copy(h, at, d, n);
            if n > whole - at {
                at = whole;
                result = Err(error(BAD));
                break;
            }
            at += n;
            prev = h[at - 1];
        }
        if c.at() > packed {
            result = Err(error(BAD));
        }
        let (used, made) = (c.at(), at - first);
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
                let mut c = Splits::new(&data, range, code);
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
                    assert_eq!((c.range, c.code, c.at()), (rc.range, rc.code, rc.input.pos));
                }
            }
        }
    }
}
