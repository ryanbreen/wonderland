//! FIPS 180-4 sections 4.1.2, 4.1.3, 6.2.2, and 6.4.2: SHA-256 and SHA-512, which are the same
//! but for the size of a word, the number of rounds, and the distances.

pub(super) use bu_sys::Settled;

macro_rules! functions {
    ($word:ty, $width:literal, $rounds:literal, $sum0:expr, $sum1:expr, $small0:expr, $small1:expr,
     $alone:path, $together:path) => {
        use super::sha2::Settled;

        /// Run the whole blocks of `blocks`, in the fastest way that this processor has.
        pub(super) fn compress(state: &mut [$word; 8], blocks: &[u8]) {
            if !alone(state, blocks) && !side_by_side(state, blocks) {
                portable(state, blocks);
            }
        }

        /// With the instructions for this hash, if the processor has them.
        fn alone(state: &mut [$word; 8], blocks: &[u8]) -> bool {
            $alone(state, &K, blocks)
        }

        /// With the schedules of several blocks side by side, if there are so many, and if the
        /// processor is quicker that way.
        fn side_by_side(state: &mut [$word; 8], blocks: &[u8]) -> bool {
            let (groups, rest) = blocks.as_chunks().0.as_chunks();
            let done = !groups.is_empty()
                && $together(
                    state,
                    &K,
                    groups,
                    #[inline(always)]
                    |state, w, _| rounds(state, w),
                );
            if done {
                portable(state, rest.as_flattened());
            }
            done
        }

        fn portable(state: &mut [$word; 8], blocks: &[u8]) {
            let mut w = [[0]; $rounds];
            bu_sys::newer(
                #[inline(always)]
                || {
                    for block in blocks.as_chunks::<$width>().0 {
                        schedule(&mut w, block);
                        let before = *state;
                        for w in w.as_chunks().0 {
                            rounds(state, w);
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
        fn schedule(w: &mut [[$word; 1]; $rounds], block: &[u8; $width]) {
            let ([a, b, c], [d, e, f]) = ($small0, $small1);
            for (word, bytes) in w.iter_mut().zip(block.as_chunks().0) {
                *word = [<$word>::from_be_bytes(*bytes)];
            }
            for t in 16..$rounds {
                let ([x], [y]) = (w[t - 15], w[t - 2]);
                w[t] = [w[t - 16][0]
                    .wrapping_add(x.rotate_right(a) ^ x.rotate_right(b) ^ (x >> c))
                    .wrapping_add(w[t - 7][0])
                    .wrapping_add(y.rotate_right(d) ^ y.rotate_right(e) ^ (y >> f))];
            }
            for (word, k) in w.iter_mut().zip(K) {
                word[0] = word[0].wrapping_add(k);
            }
        }

        /// Eight rounds, which give each register back its place, with the first words of `w`.
        #[inline(always)]
        fn rounds<const N: usize>(state: &mut [$word; 8], w: &[[$word; N]; 8]) {
            let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
            let ([i, j, k], [l, m, n]) = ($sum0, $sum1);
            // Where two of three bits differ, the third is their majority.
            let mut other = b ^ c;
            macro_rules! round {
                ($a:ident $b:ident $c:ident $d:ident $e:ident $f:ident $g:ident $h:ident $t:literal) => {
                    $h = $h
                        .wrapping_add(w[$t][0])
                        .settled()
                        .wrapping_add($e & $f)
                        .settled()
                        .wrapping_add(!$e & $g)
                        .settled()
                        .wrapping_add($e.rotate_right(l) ^ $e.rotate_right(m) ^ $e.rotate_right(n));
                    $d = $d.wrapping_add($h);
                    let differ = $a ^ $b;
                    $h = $h
                        .wrapping_add($b ^ (differ & other))
                        .settled()
                        .wrapping_add($a.rotate_right(i) ^ $a.rotate_right(j) ^ $a.rotate_right(k));
                    other = differ;
                };
            }
            round!(a b c d e f g h 0);
            round!(h a b c d e f g 1);
            round!(g h a b c d e f 2);
            round!(f g h a b c d e 3);
            round!(e f g h a b c d 4);
            round!(d e f g h a b c 5);
            round!(c d e f g h a b 6);
            round!(b c d e f g h a 7);
            let _ = other;
            *state = [a, b, c, d, e, f, g, h];
        }

        #[test]
        fn all_ways_agree() {
            super::all_ways([alone, side_by_side], compress, portable, H_INIT, $width);
        }
    };
}
pub(super) use functions;
