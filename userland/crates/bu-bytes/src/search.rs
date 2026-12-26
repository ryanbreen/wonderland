//! Places of one byte in many. These loops go over whole blocks, which the
//! compiler does with vectors in a program that is built for speed.

/// A block whose count fits in one byte, so that many bytes are added at a time.
const BLOCK: usize = 255;

fn short_count(block: &[u8], byte: u8) -> usize {
    let count = block
        .iter()
        .fold(0u8, |n, &b| n.wrapping_add(u8::from(b == byte)));
    count.into()
}

/// How often `byte` is in `text`.
pub fn count_byte(text: &[u8], byte: u8) -> usize {
    text.chunks(BLOCK).map(|b| short_count(b, byte)).sum()
}

/// The place of the `nth` occurrence of `byte`, where the first one is 1. If there are
/// fewer, how many there are.
pub fn nth_byte(text: &[u8], byte: u8, nth: usize) -> Result<usize, usize> {
    let mut seen = 0;
    for (i, block) in text.chunks(BLOCK).enumerate() {
        let here = short_count(block, byte);
        if here >= nth - seen {
            let mut places = block.iter().enumerate().filter(|(_, &b)| b == byte);
            let place = places.nth(nth - seen - 1).map(|(at, _)| i * BLOCK + at);
            return place.ok_or(seen + here);
        }
        seen += here;
    }
    Err(seen)
}

/// The same from the end, where the last occurrence is 1.
pub fn nth_last_byte(text: &[u8], byte: u8, nth: usize) -> Result<usize, usize> {
    let mut seen = 0;
    let mut end = text.len();
    for block in text.rchunks(BLOCK) {
        let here = short_count(block, byte);
        end -= block.len();
        if here >= nth - seen {
            let mut places = block.iter().enumerate().rev().filter(|(_, &b)| b == byte);
            let place = places.nth(nth - seen - 1).map(|(at, _)| end + at);
            return place.ok_or(seen + here);
        }
        seen += here;
    }
    Err(seen)
}

#[test]
fn places_are_those_of_a_plain_search() {
    let mut state = 7u32;
    for len in [0, 1, 7, 254, 255, 256, 509, 510, 511, 900] {
        let mut text = vec![0; len];
        for b in &mut text {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12345);
            *b = (state >> 16) as u8 % 5;
        }
        for byte in 0..6 {
            let mut places: Vec<_> = (0..len).filter(|&i| text[i] == byte).collect();
            let count = places.len();
            assert_eq!(count_byte(&text, byte), count);
            for reverse in [false, true] {
                let find = if reverse { nth_last_byte } else { nth_byte };
                for (i, &place) in places.iter().enumerate() {
                    assert_eq!(find(&text, byte, i + 1), Ok(place));
                }
                assert_eq!(find(&text, byte, count + 1), Err(count));
                places.reverse();
            }
        }
    }
}
