//! Places of one byte in many, and copies of a few. These loops go over whole blocks,
//! which the compiler does with vectors in a program that is built for speed.

/// Copy a text to a place of the same length. This is for words and lines: a copy of a few
/// bytes is made of two of a length that the compiler knows, which take no call.
#[inline]
pub fn copy(to: &mut [u8], text: &[u8]) {
    #[inline(always)]
    fn two<const N: usize>(to: &mut [u8], text: &[u8]) {
        if let (Some(to), Some(first)) = (to.first_chunk_mut::<N>(), text.first_chunk()) {
            *to = *first;
        }
        if let (Some(to), Some(last)) = (to.last_chunk_mut::<N>(), text.last_chunk()) {
            *to = *last;
        }
    }
    match text.len() {
        0 => {}
        1 => to[0] = text[0],
        2..=3 => two::<2>(to, text),
        4..=8 => two::<4>(to, text),
        9..=16 => two::<8>(to, text),
        17..=32 => two::<16>(to, text),
        33..=64 => two::<32>(to, text),
        65..=128 => two::<64>(to, text),
        _ => to.copy_from_slice(text),
    }
}

/// Whether two texts are the same. The memcmp of some C libraries goes byte by byte.
#[inline]
pub fn same(one: &[u8], other: &[u8]) -> bool {
    /// Whether the blocks of N bytes at the start and at the end are the same.
    #[inline(always)]
    fn ends<const N: usize>(one: &[u8], other: &[u8]) -> bool {
        one.first_chunk::<N>() == other.first_chunk() && one.last_chunk::<N>() == other.last_chunk()
    }
    #[inline(always)]
    fn block(one: &[u8], other: &[u8]) -> bool {
        one.iter().zip(other).fold(0, |any, (x, y)| any | (x ^ y)) == 0
    }
    const BLOCK: usize = 64;
    let len = one.len();
    if len != other.len() {
        return false;
    }
    match len {
        0 => true,
        1 => one[0] == other[0],
        2..=3 => ends::<2>(one, other),
        4..=7 => ends::<4>(one, other),
        8..=15 => ends::<8>(one, other),
        16..=32 => ends::<16>(one, other),
        33..=BLOCK => ends::<32>(one, other),
        _ => {
            let mut blocks = one.chunks_exact(BLOCK).zip(other.chunks_exact(BLOCK));
            blocks.all(|(x, y)| block(x, y)) && block(&one[len - BLOCK..], &other[len - BLOCK..])
        }
    }
}

/// Make a text the same as another. What it held before saves the time to clear room.
#[inline]
pub fn replace(old: &mut Vec<u8>, text: &[u8]) {
    old.resize(text.len(), 0);
    copy(old, text);
}

/// Find the first of a byte, looking at a word at a time, and at more in a long text.
#[inline]
pub fn find_byte(text: &[u8], byte: u8) -> Option<usize> {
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

/// Find the last of a byte in the same way, from the end.
#[inline]
pub fn find_last_byte(text: &[u8], byte: u8) -> Option<usize> {
    const ONES: u64 = u64::MAX / 255;
    let mut end = text.len();
    let mut words = 0;
    while let Some(chunk) = text[..end].last_chunk::<8>() {
        let other = u64::from_be_bytes(*chunk) ^ (ONES * u64::from(byte));
        // The high bit of the lowest byte that is zero, which is the last of the text.
        let found = other.wrapping_sub(ONES) & !other & (ONES << 7);
        if found != 0 {
            return Some(end - 1 - found.trailing_zeros() as usize / 8);
        }
        end -= 8;
        words += 1;
        if words == 12 {
            // A long text is quicker in blocks.
            let blocks = text[..end].rchunks_exact(32);
            let has = |chunk: &[u8]| chunk.iter().fold(false, |any, &b| any | (b == byte));
            end -= 32 * blocks.take_while(|chunk| !has(chunk)).count();
        }
    }
    text[..end].iter().rposition(|&b| b == byte)
}

/// A block whose count fits in one byte, so that many bytes are added at a time.
const BLOCK: usize = 255;

#[inline]
fn short_count(block: &[u8], byte: u8) -> usize {
    let count = block
        .iter()
        .fold(0u8, |n, &b| n.wrapping_add(u8::from(b == byte)));
    count.into()
}

/// How often `byte` is in `text`.
#[inline]
pub fn count_byte(text: &[u8], byte: u8) -> usize {
    text.chunks(BLOCK).map(|b| short_count(b, byte)).sum()
}

/// The place of the `nth` occurrence of `byte`, where the first one is 1. If there are
/// fewer, how many there are.
#[inline]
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
#[inline]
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
fn a_copy_is_whole() {
    let text: Vec<u8> = (1..40).collect();
    for len in 0..text.len() {
        let mut to = vec![0; len];
        copy(&mut to, &text[..len]);
        assert_eq!(to, text[..len]);
        to.resize(20, 0);
        replace(&mut to, &text[..len]);
        assert_eq!(to, text[..len]);
    }
}

#[test]
fn a_difference_is_seen_wherever_it_is() {
    for len in 0..300 {
        let one = vec![b'a'; len];
        let mut other = one.clone();
        assert!(same(&one, &other));
        for at in 0..len {
            other[at] ^= 0x80;
            assert!(!same(&one, &other), "{at} of {len}");
            other[at] ^= 0x80;
        }
        other.push(b'a');
        assert!(!same(&one, &other));
    }
}

#[test]
fn a_byte_is_found_wherever_it_is() {
    for len in 0..300 {
        for at in 0..len {
            let mut text = vec![b'\n' ^ 1; len];
            text[at..].fill(b'\n' | 0x80);
            assert_eq!(find_byte(&text, b'\n'), None);
            text[at] = b'\n';
            text[len - 1] = b'\n';
            assert_eq!(find_byte(&text, b'\n'), Some(at));
        }
    }
}

#[test]
fn a_last_byte_is_found_wherever_it_is() {
    for len in 0..300 {
        for at in 0..len {
            let mut text = vec![b'\n' ^ 1; len];
            text[..=at].fill(b'\n' | 0x80);
            assert_eq!(find_last_byte(&text, b'\n'), None);
            text[at] = b'\n';
            text[0] = b'\n';
            assert_eq!(find_last_byte(&text, b'\n'), Some(at));
        }
    }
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
