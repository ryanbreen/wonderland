//! Comparisons and searches of raw bytes, for texts that are mostly short.
use std::cmp::Ordering;

/// Up to eight bytes at the front, as a number that sorts the same way.
#[inline]
pub fn word(text: &[u8]) -> u64 {
    if let Some(front) = text.first_chunk() {
        return u64::from_be_bytes(*front);
    }
    // Two halves that meet or have some bytes in common.
    let end = 64 - 8 * text.len();
    if let (Some(first), Some(last)) = (text.first_chunk(), text.last_chunk()) {
        let last = u64::from(u32::from_be_bytes(*last));
        return u64::from(u32::from_be_bytes(*first)) << 32 | last << end;
    }
    let all = text.iter().fold(0, |word, &b| word << 8 | u64::from(b));
    all.unbounded_shl(end as u32)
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
