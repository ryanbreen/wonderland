//! Section 6.1.2.
use bu_sys::Settled;

const K: [u32; 4] = [0x5a827999, 0x6ed9eba1, 0x8f1bbcdc, 0xca62c1d6];

/// Run the whole blocks of `blocks`, in the fastest way that this processor has.
pub(super) fn compress(state: &mut [u32; 5], blocks: &[u8]) {
    if !alone(state, blocks) && !side_by_side(state, blocks) {
        portable(state, blocks);
    }
}

/// With the instructions for this hash, if the processor has them.
fn alone(state: &mut [u32; 5], blocks: &[u8]) -> bool {
    bu_sys::sha::sha1(state, &K, blocks)
}

/// With the schedules of several blocks side by side, if there are so many, and if the processor
/// is quicker that way.
// The closure is what makes the compiler put the rounds in their places, without calls.
#[allow(clippy::redundant_closure)]
fn side_by_side(state: &mut [u32; 5], blocks: &[u8]) -> bool {
    let (groups, rest) = blocks.as_chunks().0.as_chunks();
    let done = !groups.is_empty()
        && bu_sys::sha::sha1_together(
            state,
            &K,
            groups,
            #[inline(always)]
            |state, w, part| rounds(state, w, part),
        );
    if done {
        portable(state, rest.as_flattened());
    }
    done
}

fn portable(state: &mut [u32; 5], blocks: &[u8]) {
    let mut w = [[0]; 80];
    bu_sys::newer(
        #[inline(always)]
        || {
            for block in blocks.as_chunks::<64>().0 {
                schedule(&mut w, block);
                let before = *state;
                for (part, w) in w.as_chunks().0.iter().enumerate() {
                    rounds(state, w, part);
                }
                for (sum, value) in state.iter_mut().zip(before) {
                    *sum = sum.wrapping_add(value);
                }
            }
        },
    );
    bu_sys::wipe(w.as_chunks_mut::<8>().0);
}

/// The schedule of a block, with the constants of the rounds added.
#[inline(always)]
fn schedule(w: &mut [[u32; 1]; 80], block: &[u8; 64]) {
    for (word, bytes) in w.iter_mut().zip(block.as_chunks().0) {
        *word = [u32::from_be_bytes(*bytes)];
    }
    for t in 16..80 {
        w[t] = [(w[t - 3][0] ^ w[t - 8][0] ^ w[t - 14][0] ^ w[t - 16][0]).rotate_left(1)];
    }
    for (words, k) in w.as_chunks_mut::<20>().0.iter_mut().zip(K) {
        for word in words {
            word[0] = word[0].wrapping_add(k);
        }
    }
}

/// Five rounds, which give each register back its place: part `part` of the sixteen that a block
/// has, with the first words of `w`.
#[inline(always)]
fn rounds<const N: usize>(state: &mut [u32; 5], w: &[[u32; N]; 5], part: usize) {
    // `b` is the result of the round before, so what does not need it comes first.
    let add = |x: u32, y| x.wrapping_add(y).settled();
    match part / 4 {
        0 => five(state, w, |sum, b, c, d| add(add(sum, !b & d), b & c)),
        2 => five(state, w, |sum, b, c, d| {
            add(add(sum, c & d), b & (c ^ d).settled())
        }),
        _ => five(state, w, |sum, b, c, d| add(sum, b ^ (c ^ d).settled())),
    }
}

#[inline(always)]
fn five<const N: usize>(
    state: &mut [u32; 5],
    w: &[[u32; N]; 5],
    f: impl Fn(u32, u32, u32, u32) -> u32,
) {
    let [mut a, mut b, mut c, mut d, mut e] = *state;
    macro_rules! round {
        ($a:ident $b:ident $c:ident $d:ident $e:ident $t:literal) => {
            $e = f($e.wrapping_add(w[$t][0]).settled(), $b, $c, $d).wrapping_add($a.rotate_left(5));
            $b = $b.rotate_left(30);
        };
    }
    round!(a b c d e 0);
    round!(e a b c d 1);
    round!(d e a b c 2);
    round!(c d e a b 3);
    round!(b c d e a 4);
    *state = [a, b, c, d, e];
}

#[test]
fn all_ways_agree() {
    super::all_ways(
        [alone, side_by_side],
        compress,
        portable,
        [0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476, 7],
        64,
    );
}
