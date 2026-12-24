//! Comparisons and searches of raw bytes, for texts that are mostly short.
use std::cmp::Ordering;

/// Up to eight bytes at the front, as a number that sorts the same way.
#[inline]
pub fn word(text: &[u8]) -> u64 {
    if let Some(front) = text.first_chunk() {
        return u64::from_be_bytes(*front);
    }
    text.iter()
        .zip([56, 48, 40, 32, 24, 16, 8])
        .fold(0, |word, (&b, shift)| word | u64::from(b) << shift)
}
/// Compare bytes, a word at a time. Most of the texts here are short, and the
/// general comparison takes longer to start.
#[inline]
pub fn bytes(mut a: &[u8], mut b: &[u8]) -> Ordering {
    loop {
        let order = word(a).cmp(&word(b));
        if !order.is_eq() {
            return order;
        }
        match (a.get(8..), b.get(8..)) {
            (Some(x), Some(y)) => (a, b) = (x, y),
            // The bytes that only one has are zeros in both words.
            _ => return a.len().cmp(&b.len()),
        }
    }
}
#[test]
fn words_compare_like_bytes() {
    let texts: Vec<Vec<u8>> = (0..400_usize)
        .map(|i| {
            let mut text = vec![b'a'; i % 20];
            if let Some(b) = text.get_mut(i / 20) {
                *b = [0, 255, b'b'][i % 3];
            }
            text
        })
        .collect();
    for a in &texts {
        for b in &texts {
            assert_eq!(bytes(a, b), a.cmp(b), "{a:?} {b:?}");
        }
    }
}

/// Find the first of a byte, looking at a word at a time, and at more in a long text.
#[inline]
pub fn find(text: &[u8], byte: u8) -> Option<usize> {
    let words = |text: &[u8]| {
        const ONES: u64 = u64::MAX / 255;
        let mut chunks = text.chunks_exact(8);
        for (i, chunk) in (&mut chunks).enumerate() {
            let word = chunk.first_chunk().map_or(0, |c| u64::from_le_bytes(*c));
            let other = word ^ (ONES * u64::from(byte));
            // The high bit of the lowest byte that is zero, and of none below it.
            let found = other.wrapping_sub(ONES) & !other & (ONES << 7);
            if found != 0 {
                return Some(i * 8 + found.trailing_zeros() as usize / 8);
            }
        }
        let rest = chunks.remainder();
        let at = rest.iter().position(|&b| b == byte)?;
        Some(text.len() - rest.len() + at)
    };
    const SHORT: usize = 96;
    if text.len() <= SHORT {
        return words(text);
    }
    if let Some(at) = words(&text[..SHORT]) {
        return Some(at);
    }
    let mut chunks = text[SHORT..].chunks_exact(32);
    let at = match chunks.position(|chunk| chunk.iter().fold(false, |any, &b| any | (b == byte))) {
        Some(n) => SHORT + n * 32,
        None => text.len() - chunks.remainder().len(),
    };
    words(&text[at..]).map(|n| at + n)
}
#[test]
fn a_byte_is_found_wherever_it_is() {
    for len in 0..300 {
        for at in 0..len {
            let mut text = vec![b'\n' ^ 1; len];
            text[at..].fill(b'\n' | 0x80);
            assert_eq!(find(&text, b'\n'), None);
            text[at] = b'\n';
            text[len - 1] = b'\n';
            assert_eq!(find(&text, b'\n'), Some(at));
        }
    }
}
