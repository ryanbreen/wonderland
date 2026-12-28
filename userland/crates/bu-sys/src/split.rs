//! The binary range decoder of LZMA: Pavlov, LZMA specification (2015-06-14), "Range Decoder".
//!
//! Each decision of a bit tree waits for the one before, and which way it goes is close to
//! random, so nothing may branch on it. On x86-64 that takes a loop by hand: everything comes
//! from the borrow of one subtraction, where the compiler compares anew for each result and
//! runs out of registers.
use std::{hint::select_unpredictable, marker::PhantomData, ops::Range};

const TOP: u32 = 1 << 24;
const TOTAL: u16 = 1 << 11;

/// Where a decoder is in its input, and its interval. `code` is always below `range`. The
/// estimates in the tables are the chance of a zero in 2048ths, and never above 2048.
pub struct Splits<'a> {
    start: *const u8,
    /// Never behind `end`.
    next: *const u8,
    end: *const u8,
    /// Before here, eight bytes are left.
    #[cfg(target_arch = "x86_64")]
    enough: *const u8,
    input: PhantomData<&'a [u8]>,
    pub range: u32,
    pub code: u32,
}

/// The bits after the first one, the other way around.
#[cfg(target_arch = "x86_64")]
static REVERSED: [u8; 64] = {
    let mut all = [0; 64];
    let mut i = 2;
    while i < 64 {
        let width = (i as u8).ilog2();
        all[i] = (i as u8 ^ 1 << width).reverse_bits() >> (8 - width);
        i += 1;
    }
    all
};

#[cfg(target_arch = "x86_64")]
macro_rules! normalize {
    () => {
        "cmp {range:e}, 0x1000000
         jae 2f
         shl {range:e}, 8
         shl {code:e}, 8
         movzx {bound:e}, byte ptr [{input}]
         inc {input}
         or {code:e}, {bound:e}
         2:"
    };
}
// After this `below` is all ones for a zero and nothing for a one, and so is the borrow.
#[cfg(target_arch = "x86_64")]
macro_rules! decide {
    ($next:literal) => {
        concat!(
            "mov {bound:e}, {range:e}
             shr {bound:e}, 11
             imul {bound:e}, {estimate:e}
             sub {range:e}, {bound:e}
             mov {below:e}, {code:e}
             sub {below:e}, {bound:e}
             cmovb {range:e}, {bound:e}
             cmovae {code:e}, {below:e}\n",
            $next,
            "sbb {below}, {below}\n",
        )
    };
}
// Move the estimate a 32nd of the way towards the decision.
#[cfg(target_arch = "x86_64")]
macro_rules! learn {
    () => {
        "mov {bound:e}, {below:e}
         and {bound:e}, 31 - 2048
         add {bound:e}, {estimate:e}
         sar {bound:e}, 5
         sub {estimate:e}, {bound:e}"
    };
}

impl<'a> Splits<'a> {
    #[inline(always)]
    pub fn new(data: &'a [u8], range: u32, code: u32) -> Self {
        let Range { start, end } = data.as_ptr_range();
        Self {
            start,
            next: start,
            end,
            // `start` itself says that there are none.
            #[cfg(target_arch = "x86_64")]
            enough: data
                .get(data.len().wrapping_sub(7)..)
                .map_or(start, <[u8]>::as_ptr),
            input: PhantomData,
            range,
            code,
        }
    }
    /// How many bytes were taken.
    #[inline(always)]
    pub fn at(&self) -> usize {
        self.next.addr() - self.start.addr()
    }
    #[inline(always)]
    fn normalize(&mut self) {
        if self.range < TOP {
            self.range <<= 8;
            assert!(self.next != self.end, "nothing left");
            // SAFETY: this is not the end, so it is in the input, which is borrowed.
            unsafe {
                self.code = self.code << 8 | u32::from(*self.next);
                self.next = self.next.add(1);
            }
        }
    }
    // A shifted range has at most 21 bits and an estimate at most 11.
    #[inline(always)]
    fn bound(&mut self, p: u16) -> u32 {
        self.normalize();
        (self.range >> 11).wrapping_mul(u32::from(p))
    }
    /// A decision that the caller branches on.
    #[inline(always)]
    pub fn flag(&mut self, p: &mut u16) -> bool {
        let bound = self.bound(*p);
        if self.code < bound {
            self.range = bound;
            *p = p.wrapping_add(TOTAL.wrapping_sub(*p) >> 5);
            false
        } else {
            self.range = self.range.wrapping_sub(bound);
            self.code = self.code.wrapping_sub(bound);
            *p = p.wrapping_sub(*p >> 5);
            true
        }
    }
    #[inline(always)]
    fn decide(&mut self, p: u16) -> (bool, u16) {
        let bound = self.bound(p);
        let (rest, below) = self.code.overflowing_sub(bound);
        self.range = select_unpredictable(below, bound, self.range.wrapping_sub(bound));
        self.code = select_unpredictable(below, self.code, rest);
        let p = i32::from(p);
        let target = i32::from(below).wrapping_neg() & (31 - i32::from(TOTAL));
        (!below, p.wrapping_sub(p.wrapping_add(target) >> 5) as u16)
    }

    /// A number of as many bits as it takes to count the table, with the highest first.
    #[inline(always)]
    pub fn tree<const N: usize>(&mut self, t: &mut [u16; N]) -> usize {
        const { assert!(N.is_power_of_two() && N >= 8 && N <= 256) };
        #[cfg(target_arch = "x86_64")]
        if self.next < self.enough {
            return self.walk(t, N / 2) - N;
        }
        self.plain_tree(t)
    }
    /// The decisions from node 1 to the first node from `half` on, and the one there. That gives
    /// the node below it.
    #[cfg(target_arch = "x86_64")]
    #[inline(always)]
    fn walk<const N: usize>(&mut self, t: &mut [u16; N], half: usize) -> usize {
        assert!(N <= 256 && half >= 2 && half <= N / 2 && self.next < self.enough);
        let mut node = 2usize;
        // SAFETY: `node` is one more than the number of a node, which begins at 1 and which
        // each decision doubles, with one more or not. The loop ends with the first node
        // from `half` on. So its children, in the loop, are below N, and so is the node of
        // the decision after the loop. That makes at most eight decisions. Each takes at
        // most one byte, and there are eight.
        unsafe {
            std::arch::asm!(
                "3:",
                normalize!(),
                "movzx {next:e}, word ptr [{t} + 4 * {node} - 4]",
                decide!("cmovae {next:x}, word ptr [{t} + 4 * {node} - 2]\n"),
                learn!(),
                "mov word ptr [{t} + 2 * {node} - 2], {estimate:x}",
                "lea {node}, [{below} + 2 * {node}]",
                "mov {estimate:e}, {next:e}",
                "cmp {node}, {half}",
                "jbe 3b",
                normalize!(),
                decide!(""),
                learn!(),
                "mov word ptr [{t} + 2 * {node} - 2], {estimate:x}",
                "lea {node}, [{below} + 2 * {node}]",
                half = in(reg) half,
                t = in(reg) t.as_mut_ptr(),
                input = inout(reg) self.next,
                range = inout(reg) self.range,
                code = inout(reg) self.code,
                node = inout(reg) node,
                estimate = inout(reg) u32::from(t[1]) => _,
                next = out(reg) _,
                bound = out(reg) _,
                below = out(reg) _,
                options(nostack),
            );
        }
        node.wrapping_sub(1)
    }
    // Both estimates that a decision can lead to are read while it is made, and it takes one of
    // them.
    #[inline(always)]
    fn plain_tree<const N: usize>(&mut self, t: &mut [u16; N]) -> usize {
        let mask = N - 1;
        let mut node = 1;
        let mut p = t[1];
        for _ in 0..N.trailing_zeros() {
            let next = node << 1;
            // Behind the last decision these are any two.
            let (zero, one) = (t[next & mask], t[(next + 1) & mask]);
            let (up, new) = self.decide(p);
            t[node & mask] = new;
            p = select_unpredictable(up, one, zero);
            node = next | usize::from(up);
        }
        node - N
    }

    /// A number of `width` bits with the lowest first.
    #[inline(always)]
    pub fn reverse<const N: usize>(&mut self, t: &mut [u16; N], width: usize) -> usize {
        const { assert!(N <= 32) };
        #[cfg(target_arch = "x86_64")]
        if self.next < self.enough && (2..=5).contains(&width) {
            return usize::from(REVERSED[self.walk(t, 1 << (width - 1)) & 63]);
        }
        self.plain_reverse(t, width)
    }
    #[inline(always)]
    fn plain_reverse<const N: usize>(&mut self, t: &mut [u16; N], width: usize) -> usize {
        let mask = N - 1;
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

    /// `width` bits, up to 26, that are a zero as often as a one, or nothing where the end of an
    /// interval of odd length is left over.
    #[inline(always)]
    pub fn direct(&mut self, width: usize) -> Option<usize> {
        #[cfg(target_arch = "x86_64")]
        if self.next < self.enough && (1..=26).contains(&width) {
            let mut value = 0usize;
            // SAFETY: each halving takes at most one byte, and after one the range is 2^31 or
            // more, or 2^24 or more, so that another takes eight halvings. That is four bytes
            // for 26, and there are eight.
            unsafe {
                std::arch::asm!(
                    "3:",
                    "cmp {range:e}, 0x1000000",
                    "jae 2f",
                    // What is left over would be lost in the shift.
                    "cmp {code:e}, {range:e}",
                    "jae 4f",
                    "shl {range:e}, 8",
                    "shl {code:e}, 8",
                    "movzx {rest:e}, byte ptr [{input}]",
                    "inc {input}",
                    "or {code:e}, {rest:e}",
                    "2:",
                    "shr {range:e}, 1",
                    "mov {rest:e}, {code:e}",
                    "sub {rest:e}, {range:e}",
                    "cmovae {code:e}, {rest:e}",
                    "cmc",
                    "adc {value:e}, {value:e}",
                    "dec {width:e}",
                    "jnz 3b",
                    "4:",
                    input = inout(reg) self.next,
                    range = inout(reg) self.range,
                    code = inout(reg) self.code,
                    value = inout(reg) value,
                    width = inout(reg) width => _,
                    rest = out(reg) _,
                    options(nostack, readonly),
                );
            }
            // Once `code` is not below `range`, no halving brings it back.
            return (self.code < self.range).then_some(value);
        }
        self.plain_direct(width)
    }
    #[inline(always)]
    fn plain_direct(&mut self, mut width: usize) -> Option<usize> {
        let mut value = 0;
        while width != 0 {
            if self.range < TOP {
                // This clears the low eight bits, so the halvings up to the next normalization
                // are exact and equal one shift.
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

    /// A byte that probably is not `predict`. Its bits come from the second or the third table,
    /// by the bit of `predict`, as long as they agree with it, and then from the first.
    #[inline(always)]
    pub fn matched(&mut self, t: &mut [u16; 768], predict: u8) -> usize {
        #[cfg(target_arch = "x86_64")]
        if self.next < self.enough {
            let bits = u32::from(predict) << 1;
            let first = 257 + (bits & 256) as usize;
            let mut place = first;
            // SAFETY: the low eight bits of `place` are the number of a node, which begins at 1
            // and which each decision doubles, with one more or not. The loop ends at the first
            // node from 128 on. In the loop, the two places that a decision can lead to are
            // that of a node below 256, and in the case that it agrees 256 or 512 more. So all
            // are below 768. That makes eight decisions. Each takes at most one byte, and there
            // are eight.
            unsafe {
                std::arch::asm!(
                    "3:",
                    // The places if the decision agrees with bit 256, and if it does not.
                    "movzx {no:e}, {place:l}",
                    "bt {bits:e}, 8",
                    "adc {no:e}, {no:e}",
                    "lea {yes:e}, [2 * {bits:r}]",
                    "and {yes:e}, {agree:e}",
                    "add {yes:e}, {agree:e}",
                    "add {yes:e}, {no:e}",
                    "xor {no:e}, 1",
                    normalize!(),
                    "movzx {next:e}, word ptr [{t} + 2 * {yes}]",
                    decide!(""),
                    "mov {bound:e}, {below:e}",
                    "xor {bound:e}, {bits:e}",
                    "and {agree:e}, {bound:e}",
                    "add {bits:e}, {bits:e}",
                    "test {bound:e}, 256",
                    "cmovz {next:x}, word ptr [{t} + 2 * {no}]",
                    "cmovz {yes:e}, {no:e}",
                    learn!(),
                    "mov word ptr [{t} + 2 * {place}], {estimate:x}",
                    "mov {place:e}, {yes:e}",
                    "mov {estimate:e}, {next:e}",
                    "test {place:l}, {place:l}",
                    "jns 3b",
                    normalize!(),
                    decide!(""),
                    learn!(),
                    "mov word ptr [{t} + 2 * {place}], {estimate:x}",
                    "lea {place}, [{below} + 2 * {place} + 1]",
                    t = in(reg) t.as_mut_ptr(),
                    input = inout(reg) self.next,
                    range = inout(reg) self.range,
                    code = inout(reg) self.code,
                    place = inout(reg) place,
                    estimate = inout(reg) u32::from(t[first]) => _,
                    bits = inout(reg) bits => _,
                    agree = inout(reg) 256 => _,
                    yes = out(reg) _,
                    no = out(reg) _,
                    next = out(reg) _,
                    bound = out(reg) _,
                    below = out(reg) _,
                    options(nostack),
                );
            }
            return place & 255;
        }
        self.plain_matched(t, predict)
    }
    #[inline(always)]
    fn plain_matched(&mut self, t: &mut [u16; 768], predict: u8) -> usize {
        // The byte's bits follow a zero, for a look past the last one.
        let bits = usize::from(predict) << 1;
        let table = |i: usize| (1 + (bits >> i & 1)) << 8;
        let mut node = 1;
        let mut place = table(8) + 1;
        let mut p = t[place];
        for i in (1..=8).rev() {
            let expected = bits >> i & 1;
            // The same table or its neighbor as long as the bits agree, and then the first.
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
}

#[cfg(all(test, target_arch = "x86_64"))]
mod tests {
    use super::*;

    fn random(state: &mut u64) -> u32 {
        *state = state.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(11);
        (*state >> 33) as u32
    }

    /// Both versions, from the same place, with the same estimates, and what they leave.
    fn both<const N: usize>(
        seed: &mut u64,
        hand: impl Fn(&mut Splits, &mut [u16; N]) -> Option<usize>,
        plain: impl Fn(&mut Splits, &mut [u16; N]) -> Option<usize>,
    ) {
        // Eight bytes are just enough for the version by hand.
        let data: [u8; 8] = std::array::from_fn(|_| random(seed) as u8);
        // Lopsided estimates, as in a real table, make long runs without a new byte.
        let few = random(seed) % 3;
        let mut one: [u16; N] = std::array::from_fn(|_| match few {
            0 => 31,
            1 => 2017,
            _ => 31 + (random(seed) % 1987) as u16,
        });
        let mut other = one;
        let range = random(seed) << 1 >> (random(seed) % 13) | 1 << 18;
        let code = random(seed) % range;
        let mut a = Splits::new(&data, range, code);
        let mut b = Splits::new(&data, range, code);
        assert!(a.next < a.enough);
        let got = hand(&mut a, &mut one);
        assert_eq!(got, plain(&mut b, &mut other));
        if got.is_some() {
            assert_eq!((a.at(), a.range, a.code), (b.at(), b.range, b.code));
            assert_eq!(one, other);
        }
    }

    #[test]
    fn decisions_by_hand_are_those_of_the_plain_version() {
        let mut s = 1;
        for i in 0..20_000 {
            both::<8>(&mut s, |c, t| Some(c.tree(t)), |c, t| Some(c.plain_tree(t)));
            both::<64>(&mut s, |c, t| Some(c.tree(t)), |c, t| Some(c.plain_tree(t)));
            both::<256>(&mut s, |c, t| Some(c.tree(t)), |c, t| Some(c.plain_tree(t)));
            let width = 1 + i % 5;
            let (hand, plain) = (
                |c: &mut Splits, t: &mut _| Some(c.reverse::<32>(t, width)),
                |c: &mut Splits, t: &mut _| Some(c.plain_reverse::<32>(t, width)),
            );
            both(&mut s, hand, plain);
            let byte = i as u8;
            let (hand, plain) = (
                |c: &mut Splits, t: &mut _| Some(c.matched(t, byte)),
                |c: &mut Splits, t: &mut _| Some(c.plain_matched(t, byte)),
            );
            both(&mut s, hand, plain);
            let width = 1 + i % 26;
            let (hand, plain) = (
                |c: &mut Splits, _: &mut [u16; 1]| c.direct(width),
                |c: &mut Splits, _: &mut [u16; 1]| c.plain_direct(width),
            );
            both(&mut s, hand, plain);
        }
    }

    #[test]
    #[should_panic = "nothing left"]
    fn an_input_that_ends_is_not_read_on() {
        let mut c = Splits::new(&[1, 2, 3], 1 << 24, 5);
        for _ in 0..4 {
            c.tree(&mut [1024; 256]);
        }
    }
}
