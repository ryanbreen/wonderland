//! The block format: how sequences are read and written.
use crate::{Fault, WINDOW};

/// A length this long goes on in the bytes that follow the token.
const MORE: usize = 15;
/// The shortest match.
pub const LEAST: usize = 4;
/// End of block conditions: the last five bytes are literals, and the last match starts
/// twelve bytes before the end or earlier.
pub const TAIL: usize = 5;
pub const LAST: usize = 12;

/// Copies go by whole steps, and can pass their end by this much.
pub const STEP: usize = 16;

/// The output of a frame, as far back as a match can reach.
pub struct Window {
    data: Vec<u8>,
    /// Where the next block goes.
    end: usize,
    /// The most that a block expands to.
    most: usize,
    /// Whether a block can refer to those before it.
    linked: bool,
}
impl Window {
    pub fn new(most: usize, linked: bool) -> Self {
        Self {
            data: Vec::new(),
            end: 0,
            most,
            linked,
        }
    }
    /// Make room for a block, and return how much of the output before it can be used.
    fn turn(&mut self, room: usize) -> usize {
        if !self.linked {
            self.end = 0;
        } else if self.end + room + STEP > self.data.len() && self.end > WINDOW {
            // Small blocks move the window only once in a while.
            let kept = self.end - WINDOW;
            if self.data.len() >= WINDOW + 4 * self.most.min(1 << 20) {
                self.data.copy_within(kept..self.end, 0);
                self.end = WINDOW;
            }
        }
        let need = self.end + room + STEP;
        if self.data.len() < need {
            self.data.resize(need, 0);
        }
        self.end.min(WINDOW)
    }
    pub fn copy(&mut self, plain: &[u8]) -> &[u8] {
        self.turn(plain.len());
        let start = self.end;
        self.end += plain.len();
        self.data[start..self.end].copy_from_slice(plain);
        &self.data[start..self.end]
    }
    pub fn expand(&mut self, packed: &[u8]) -> Result<&[u8], Fault> {
        // No byte stands for more than 255. Room for the largest block, in each of many
        // small frames, would cost far more time than the data are worth.
        let room = self.most.min(packed.len().saturating_mul(255));
        let before = self.turn(room);
        let start = self.end;
        let out = &mut self.data[start - before..start + room + STEP];
        let end = expand(packed, out, before).ok_or(Fault::Data)?;
        self.end = start - before + end;
        Ok(&self.data[start..self.end])
    }
}

/// The rest of a length whose first part was the most that the token can hold.
#[inline]
fn longer(packed: &[u8], at: &mut usize) -> Option<usize> {
    let mut sum = MORE;
    loop {
        let byte = *packed.get(*at)?;
        *at += 1;
        // One block is at most 4 MiB, so this stays small.
        sum += usize::from(byte);
        if byte != 255 {
            return Some(sum);
        }
    }
}

#[inline(always)]
fn step(data: &[u8], at: usize) -> Option<[u8; STEP]> {
    data.get(at..)?.first_chunk().copied()
}

/// Expand a block to `out[at..]`, and return its end. The last `STEP` bytes of `out` are
/// not for data.
fn expand(packed: &[u8], out: &mut [u8], start: usize) -> Option<usize> {
    let limit = out.len() - STEP;
    let (mut from, mut at) = (0, start);
    loop {
        let token = usize::from(*packed.get(from)?);
        from += 1;
        let mut count = token >> 4;
        match step(packed, from) {
            Some(bytes) if count < MORE && at <= limit => {
                *out.get_mut(at..)?.first_chunk_mut()? = bytes;
            }
            _ => {
                if count == MORE {
                    count = longer(packed, &mut from)?;
                }
                let bytes = packed.get(from..from + count)?;
                if count > limit.checked_sub(at)? {
                    return None;
                }
                out[at..at + count].copy_from_slice(bytes);
            }
        }
        from += count;
        at += count;
        if from == packed.len() {
            return (at <= limit).then_some(at);
        }
        let &[low, high] = packed.get(from..)?.first_chunk()?;
        from += 2;
        let distance = usize::from(u16::from_le_bytes([low, high]));
        let mut count = token & MORE;
        if count == MORE {
            count = longer(packed, &mut from)?;
        }
        count += LEAST;
        let source = at.checked_sub(distance)?;
        if distance == 0 || count > limit.checked_sub(at)? {
            return None;
        }
        if distance >= STEP {
            let mut done = 0;
            while done < count {
                let bytes = step(out, source + done)?;
                *out.get_mut(at + done..)?.first_chunk_mut()? = bytes;
                done += STEP;
            }
        } else if distance == 1 {
            let byte = out[source];
            out[at..at + count].fill(byte);
        } else {
            // What is copied is a repeat too, so each turn can copy twice as much.
            let mut done = 0;
            while done < count {
                let part = (distance + done).min(count - done);
                out.copy_within(source..source + part, at + done);
                done += part;
            }
        }
        at += count;
    }
}

#[inline]
fn extend(out: &mut Vec<u8>, count: usize) {
    if let Some(mut rest) = count.checked_sub(MORE) {
        while rest >= 255 {
            out.push(255);
            rest -= 255;
        }
        out.push(rest as u8);
    }
}

/// Append literals and the match after them.
#[inline]
pub fn sequence(out: &mut Vec<u8>, literals: &[u8], length: usize, distance: usize) {
    let (count, length) = (literals.len(), length - LEAST);
    out.push((count.min(MORE) << 4 | length.min(MORE)) as u8);
    extend(out, count);
    out.extend_from_slice(literals);
    out.extend_from_slice(&(distance as u16).to_le_bytes());
    extend(out, length);
}

/// Append the literals that end a block.
pub fn finish(out: &mut Vec<u8>, literals: &[u8]) {
    out.push((literals.len().min(MORE) << 4) as u8);
    extend(out, literals.len());
    out.extend_from_slice(literals);
}

#[inline(always)]
pub fn word(data: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(data[at..at + 4].try_into().unwrap_or_default())
}
#[inline(always)]
pub fn long(data: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(data[at..at + 8].try_into().unwrap_or_default())
}

/// How many bytes are the same at two places, where the later one stops at `end`.
#[inline(always)]
pub fn common(data: &[u8], early: usize, late: usize, end: usize) -> usize {
    let mut count = 0;
    while late + count + 8 <= end {
        let other = long(data, early + count) ^ long(data, late + count);
        if other != 0 {
            return count + other.trailing_zeros() as usize / 8;
        }
        count += 8;
    }
    while late + count < end && data[early + count] == data[late + count] {
        count += 1;
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lengths on both sides of each limit of the token, and distances shorter than a step.
    #[test]
    fn sequences_expand_to_what_they_were_made_from() {
        for distance in [1, 2, 3, 7, 15, 16, 17, 40] {
            for (count, length) in [(40, 4), (40, 18), (40, 19), (54, 20), (295, 273), (300, 274), (300, 9000)] {
                let literals: Vec<u8> = (0..count).map(|n| (n * 7 % 251) as u8).collect();
                let mut packed = Vec::new();
                sequence(&mut packed, &literals, length, distance);
                finish(&mut packed, b"the end");
                let mut expected = literals.clone();
                for _ in 0..length {
                    expected.push(expected[expected.len() - distance]);
                }
                expected.extend(b"the end");
                let mut window = Window::new(1 << 16, true);
                assert_eq!(window.expand(&packed), Ok(&expected[..]));
            }
        }
    }

    #[test]
    fn a_small_block_takes_little_memory() {
        let mut window = Window::new(8 << 20, false);
        assert_eq!(window.expand(b"\x10a"), Ok(&b"a"[..]));
        assert!(window.data.len() < 1 << 10);
    }

    #[test]
    fn a_block_stays_within_its_size_and_its_window() {
        let mut packed = Vec::new();
        sequence(&mut packed, b"abcd", 65_527, 4);
        finish(&mut packed, b"12345");
        assert_eq!(Window::new(1 << 16, true).expand(&packed).unwrap().len(), 1 << 16);
        packed.clear();
        sequence(&mut packed, b"abcd", 65_528, 4);
        finish(&mut packed, b"12345");
        assert!(Window::new(1 << 16, true).expand(&packed).is_err());
        // One byte before the start, and what an independent block must not use.
        packed.clear();
        sequence(&mut packed, b"abcd", 4, 5);
        finish(&mut packed, b"12345");
        for linked in [true, false] {
            let mut window = Window::new(1 << 16, linked);
            assert!(window.expand(&packed).is_err());
            window.copy(b"0");
            assert_eq!(window.expand(&packed).is_ok(), linked);
        }
        assert!(Window::new(1 << 16, true).expand(&[0x10, b'a', 0, 0, 0]).is_err());
    }
}
