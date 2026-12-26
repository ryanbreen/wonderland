/// The bytes of the alphabet by rank, for the encoder: from the low byte of a word to its high
/// one. Any padding follows the real occurrence of a byte, even when the alphabet includes zero.
/// (The decoder uses bu_sys::front. Vectors do not make this side faster by more than 4%.)
pub(super) struct Dictionary([u64; 32]);

impl Dictionary {
    pub(super) fn new(alphabet: &[u8]) -> Self {
        let mut words = [0; 32];
        for (i, &b) in alphabet.iter().enumerate() {
            words[i / 8] |= u64::from(b) << (8 * (i % 8));
        }
        Self(words)
    }

    /// Move a byte to the front, and return the rank that it had.
    #[inline(always)]
    pub(super) fn encode(&mut self, byte: u8) -> usize {
        const ONES: u64 = 0x0101_0101_0101_0101;
        let needle = u64::from(byte) * ONES;
        let mut carry = u64::from(byte);
        for (i, word) in self.0.iter_mut().enumerate() {
            // Subtracting one sets the high bit of a zero byte. A
            // borrow may mark later lanes, but the first match is exact.
            let diff = *word ^ needle;
            let matches = diff.wrapping_sub(ONES) & !diff & (ONES << 7);
            let moved = (*word << 8) | carry;
            if matches != 0 {
                let lane = matches.trailing_zeros() / 8;
                let keep = 0xffff_ffff_ffff_ff00 << (lane * 8);
                *word = (*word & keep) | (moved & !keep);
                return i * 8 + lane as usize;
            }
            carry = *word >> 56;
            *word = moved;
        }
        unreachable!("the alphabet contains every block byte")
    }
}

#[cfg(test)]
mod tests {
    use super::Dictionary;

    #[test]
    fn promotion_matches_byte_rotation() {
        for len in [7, 9, 255, 256] {
            let mut bytes: Vec<_> = (0..len).map(|i| i as u8).collect();
            let mut encoder = Dictionary::new(&bytes);
            for rank in (0..len).rev().chain(0..len) {
                assert_eq!(encoder.encode(bytes[rank]), rank);
                bytes[..=rank].rotate_right(1);
                assert_eq!(encoder.0, Dictionary::new(&bytes).0);
            }
        }
    }
}
