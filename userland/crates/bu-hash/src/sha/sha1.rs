//! Section 6.1.2.
const K: [u32; 4] = [0x5a827999, 0x6ed9eba1, 0x8f1bbcdc, 0xca62c1d6];

pub(super) fn compress(state: &mut [u32; 5], blocks: &[u8]) {
    if !bu_sys::sha::sha1(state, &K, blocks) {
        portable(state, blocks);
    }
}

fn portable(state: &mut [u32; 5], blocks: &[u8]) {
    let mut w = [0u32; 16];
    for block in blocks.chunks_exact(64) {
        for (word, chunk) in w.iter_mut().zip(block.as_chunks().0) {
            *word = u32::from_be_bytes(*chunk);
        }
        let mut s = *state;
        rounds::<0>(&mut s, &mut w, |b, c, d| (b & c) ^ (!b & d));
        rounds::<20>(&mut s, &mut w, |b, c, d| b ^ c ^ d);
        rounds::<40>(&mut s, &mut w, |b, c, d| (b & c) ^ (b & d) ^ (c & d));
        rounds::<60>(&mut s, &mut w, |b, c, d| b ^ c ^ d);
        for (sum, value) in state.iter_mut().zip(s) {
            *sum = sum.wrapping_add(value);
        }
    }
    bu_sys::wipe(&mut w);
}

/// Twenty rounds from FIRST. `w` holds the last sixteen words of the
/// schedule, as section 6.1.3 allows.
#[inline(always)]
fn rounds<const FIRST: usize>(
    s: &mut [u32; 5],
    w: &mut [u32; 16],
    f: impl Fn(u32, u32, u32) -> u32,
) {
    let [mut a, mut b, mut c, mut d, mut e] = *s;
    for t in FIRST..FIRST + 20 {
        if t >= 16 {
            let new = w[(t + 13) % 16] ^ w[(t + 8) % 16] ^ w[(t + 2) % 16] ^ w[t % 16];
            w[t % 16] = new.rotate_left(1);
        }
        let next = a
            .rotate_left(5)
            .wrapping_add(f(b, c, d))
            .wrapping_add(e)
            .wrapping_add(K[FIRST / 20])
            .wrapping_add(w[t % 16]);
        (a, b, c, d, e) = (next, a, b.rotate_left(30), c, d);
    }
    *s = [a, b, c, d, e];
}

#[test]
fn both_ways_agree() {
    super::both_ways(
        compress,
        portable,
        [0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476, 7],
    );
}
