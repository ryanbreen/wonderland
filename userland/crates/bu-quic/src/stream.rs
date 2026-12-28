//! The bytes of a stream in one direction, and those of the handshake, which
//! packets can lose, repeat, and bring in any order (RFC 9000 section 2).
use crate::{wire::code, Fault, Ranges};
use std::collections::{BTreeMap, VecDeque};

/// What a side sends. The bytes stay until the other side acknowledged them.
#[derive(Default)]
pub(crate) struct Sender {
    data: VecDeque<u8>,
    /// The offset of the first byte in `data`.
    base: u64,
    /// The offset of the first byte that was never sent.
    next: u64,
    acknowledged: Ranges,
    lost: Ranges,
    /// The end of the stream was said, has to be sent, and was acknowledged.
    pub(crate) ended: bool,
    end_waits: bool,
    end_known: bool,
}
/// A part of a stream: its offset, its length, and whether the end follows.
pub(crate) type Part = (u64, usize, bool);
impl Sender {
    pub(crate) fn write(&mut self, data: &[u8]) {
        self.data.extend(data);
    }
    pub(crate) fn end(&mut self) {
        self.ended = true;
        self.end_waits = true;
    }
    /// The offset after the last byte that is here.
    pub(crate) fn top(&self) -> u64 {
        self.base + self.data.len() as u64
    }
    /// How many bytes wait for an acknowledgment or for their turn.
    pub(crate) fn held(&self) -> usize {
        self.data.len()
    }
    pub(crate) fn sent(&self) -> u64 {
        self.next
    }
    /// Whether all of it went out at least once.
    pub(crate) fn gone(&self) -> bool {
        self.ended && !self.end_waits && self.next == self.top()
    }
    /// Whether the other side has all of it.
    pub(crate) fn over(&self) -> bool {
        self.end_known && self.data.is_empty()
    }
    /// Whether there is something to send when new bytes have to stay below
    /// `limit`.
    pub(crate) fn waits(&self, limit: u64) -> bool {
        let end = self.end_waits && self.next == self.top();
        self.lost.len() > 0 || self.next < self.top().min(limit) || end
    }
    /// The next part to send, of at most `room` bytes. Lost bytes go first, and
    /// new ones stay below `limit`.
    pub(crate) fn take(&mut self, room: usize, limit: u64) -> Option<Part> {
        let (from, to) = match self.lost.first() {
            Some(lost) => lost,
            None => (self.next, self.top().min(limit).max(self.next)),
        };
        let to = to.min(from + room as u64);
        self.lost.remove(from, to);
        self.next = self.next.max(to);
        let end = self.end_waits && to == self.top();
        if from == to && !end {
            return None;
        }
        self.end_waits &= !end;
        Some((from, (to - from) as usize, end))
    }
    /// Append the bytes of a part.
    pub(crate) fn copy(&self, (offset, size, _): Part, out: &mut Vec<u8>) {
        let from = (offset - self.base) as usize;
        let (first, second) = self.data.as_slices();
        let split = first.len().clamp(from, from + size);
        out.extend(&first[from.min(first.len())..split.min(first.len())]);
        let skip = first.len();
        if from + size > skip {
            out.extend(&second[from.max(skip) - skip..from + size - skip]);
        }
    }
    pub(crate) fn acknowledge(&mut self, (offset, size, end): Part) {
        let to = offset + size as u64;
        self.lost.remove(offset, to);
        self.acknowledged.add(offset.max(self.base), to);
        if let Some((from, to)) = self.acknowledged.first() {
            if from == self.base {
                self.data.drain(..(to - from) as usize);
                self.base = to;
                self.acknowledged.drop_first();
            }
        }
        if end {
            self.end_known = true;
            self.end_waits = false;
        }
    }
    /// Send a part again, except for what arrived in another packet.
    pub(crate) fn lose(&mut self, (offset, size, end): Part) {
        let to = offset + size as u64;
        self.lost.add(offset.max(self.base), to);
        for (from, to) in self.acknowledged.iter() {
            self.lost.remove(from, to);
        }
        self.end_waits |= end && !self.end_known;
    }
    /// Send everything again from the start, as after a Retry.
    pub(crate) fn restart(&mut self) {
        self.lost = Ranges::default();
        self.next = self.base;
        self.end_waits = self.ended;
    }
}

/// More gaps than this between the bytes that arrived mean an attack on the
/// memory of this side.
const GAPS: usize = 10_000;

/// What a side receives.
#[derive(Default)]
pub(crate) struct Receiver {
    /// The bytes that are next to read.
    ready: Vec<u8>,
    /// The offset after those.
    next: u64,
    /// The bytes after a gap, by their offset. No two parts touch.
    later: BTreeMap<u64, VecDeque<u8>>,
    /// The offset after the last byte that arrived.
    pub(crate) top: u64,
    pub(crate) end: Option<u64>,
}
impl Receiver {
    /// Take bytes that arrived, and return how far they go beyond the others.
    pub(crate) fn add(&mut self, offset: u64, data: &[u8], end: bool) -> Result<u64, Fault> {
        let to = offset + data.len() as u64;
        self.finish(to, end)?;
        let more = to.saturating_sub(self.top);
        self.top += more;
        self.insert(offset, data)?;
        Ok(more)
    }
    /// Check an offset against the end of the stream (RFC 9000 section 4.5).
    pub(crate) fn finish(&mut self, to: u64, end: bool) -> Result<(), Fault> {
        let known = self
            .end
            .is_some_and(|known| to > known || end && to != known);
        if known || end && to < self.top {
            return Err(Fault::Broken(code::FINAL_SIZE, "another end of a stream"));
        }
        if end {
            self.end = Some(to);
        }
        Ok(())
    }
    fn insert(&mut self, mut offset: u64, mut data: &[u8]) -> Result<(), Fault> {
        let old = self.next.saturating_sub(offset).min(data.len() as u64);
        (offset, data) = (offset + old, &data[old as usize..]);
        if data.is_empty() {
            return Ok(());
        }
        if offset == self.next {
            self.append(data);
            while let Some(entry) = self.later.first_entry() {
                if *entry.key() > self.next {
                    break;
                }
                let (from, mut part) = entry.remove_entry();
                let old = (self.next - from) as usize;
                part.drain(..old.min(part.len()));
                let (first, second) = part.as_slices();
                self.append(first);
                self.append(second);
            }
            return Ok(());
        }
        // Fill the gaps around the parts that are here.
        let to = offset + data.len() as u64;
        while offset < to {
            let before = self.later.range(..=offset).next_back();
            let before = before.map(|(from, part)| *from + part.len() as u64);
            if let Some(end) = before.filter(|end| *end > offset) {
                offset = end;
                continue;
            }
            let after = self.later.range(offset + 1..).next();
            let stop = after.map_or(to, |(from, _)| to.min(*from));
            let part = &data[data.len() - (to - offset) as usize..][..(stop - offset) as usize];
            self.join(offset, part);
            offset = stop;
        }
        if self.later.len() > GAPS {
            return Err(Fault::Broken(code::INTERNAL, "too many gaps in a stream"));
        }
        Ok(())
    }

    /// Add a part that fills a gap or a piece of one. Of two parts that touch
    /// then, the bytes of the smaller one move, so the order in which many
    /// arrive does not matter.
    fn join(&mut self, offset: u64, data: &[u8]) {
        let before = self.later.range_mut(..offset).next_back();
        let touching = before.filter(|(from, part)| **from + part.len() as u64 == offset);
        let from = match touching {
            Some((from, part)) => {
                part.extend(data);
                *from
            }
            None => {
                self.later.insert(offset, data.to_vec().into());
                offset
            }
        };
        let to = offset + data.len() as u64;
        if let Some(mut after) = self.later.remove(&to) {
            if let Some(part) = self.later.get_mut(&from) {
                if part.len() < after.len() {
                    std::mem::swap(part, &mut after);
                    after.into_iter().rev().for_each(|b| part.push_front(b));
                } else {
                    part.extend(after);
                }
            }
        }
    }
    fn append(&mut self, data: &[u8]) {
        self.ready.extend(data);
        self.next += data.len() as u64;
    }
    /// Move the bytes that are next to `out`, and return how many they are.
    pub(crate) fn read(&mut self, out: &mut Vec<u8>) -> usize {
        let count = self.ready.len();
        if out.is_empty() {
            std::mem::swap(out, &mut self.ready);
        } else {
            out.append(&mut self.ready);
        }
        self.ready.clear();
        count
    }
    pub(crate) fn readable(&self) -> bool {
        !self.ready.is_empty()
    }
    /// Whether all of the stream arrived and was read.
    pub(crate) fn over(&self) -> bool {
        self.ready.is_empty() && self.end == Some(self.next)
    }
    /// Whether all of the stream arrived.
    pub(crate) fn whole(&self) -> bool {
        self.end == Some(self.next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn next(seed: &mut u64, below: u64) -> u64 {
        *seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        (*seed >> 33) % below
    }

    #[test]
    fn parts_in_any_order() {
        let text: Vec<u8> = (0..5000u32).map(|i| (i * 7 % 251) as u8).collect();
        let mut seed = 3;
        for _ in 0..50 {
            let mut receiver = Receiver::default();
            let (mut out, mut more) = (Vec::new(), 0);
            while !receiver.over() {
                let from = next(&mut seed, 5000) as usize;
                let to = (from + next(&mut seed, 400) as usize).min(5000);
                let end = to == 5000;
                more += receiver.add(from as u64, &text[from..to], end).unwrap();
                if next(&mut seed, 5) == 0 {
                    receiver.read(&mut out);
                }
                let touching = receiver.later.iter().zip(receiver.later.iter().skip(1));
                for ((from, part), (after, _)) in touching {
                    assert!(from + (part.len() as u64) < *after);
                }
                if out.len() + receiver.ready.len() == 5000 {
                    receiver.read(&mut out);
                }
            }
            assert_eq!((&out, more), (&text, 5000));
        }
    }

    /// Parts that come from the last to the first cost no more than others.
    #[test]
    fn parts_from_the_end() {
        const PART: u64 = 1000;
        let mut receiver = Receiver::default();
        for at in (0..9000).rev() {
            receiver.add(at * PART, &[at as u8; 1000], false).unwrap();
            assert!(receiver.later.len() < 2);
        }
        let mut out = Vec::new();
        assert_eq!(receiver.read(&mut out), 9_000_000);
        assert!(out
            .chunks(1000)
            .zip(0..9000)
            .all(|(part, at)| part == [at as u8; 1000]));
    }

    #[test]
    fn a_stream_has_one_end() {
        let mut receiver = Receiver::default();
        receiver.add(0, b"abc", false).unwrap();
        assert!(receiver.finish(2, true).is_err());
        receiver.add(3, b"", true).unwrap();
        assert!(receiver.add(3, b"d", false).is_err());
        assert!(receiver.finish(4, true).is_err());
        assert_eq!(receiver.add(0, b"abc", true).unwrap(), 0);
        let mut many = Receiver::default();
        let result = (1..).find_map(|n| many.add(2 * n, b"a", false).err());
        assert!(matches!(result, Some(Fault::Broken(code::INTERNAL, _))));
    }

    /// Parts get lost and acknowledged at random until all of them arrived.
    #[test]
    fn lost_parts_go_again() {
        let text: Vec<u8> = (0..9000u32).map(|i| (i * 11 % 253) as u8).collect();
        let mut seed = 5;
        for _ in 0..30 {
            let (mut sender, mut receiver) = (Sender::default(), Receiver::default());
            let (mut open, mut out) = (Vec::new(), Vec::new());
            let mut written = 0;
            while !sender.over() {
                if written < text.len() {
                    let to = (written + next(&mut seed, 900) as usize).min(text.len());
                    sender.write(&text[written..to]);
                    written = to;
                    if to == text.len() {
                        sender.end();
                    }
                }
                let limit = receiver.next + 2000;
                while sender.waits(limit) {
                    let room = 1 + next(&mut seed, 300) as usize;
                    let part = sender.take(room, limit).unwrap();
                    let mut data = Vec::new();
                    sender.copy(part, &mut data);
                    assert!(data.len() == part.1 && sender.sent() <= limit);
                    let arrives = next(&mut seed, 4) > 0;
                    if arrives {
                        receiver.add(part.0, &data, part.2).unwrap();
                    }
                    open.push((part, arrives));
                }
                let at = next(&mut seed, 1 + open.len() as u64) as usize;
                if at < open.len() {
                    let (part, arrived) = open.swap_remove(at);
                    // A part can count as lost before its acknowledgment comes.
                    if !arrived || next(&mut seed, 6) == 0 {
                        sender.lose(part);
                    }
                    if arrived {
                        sender.acknowledge(part);
                    }
                }
                receiver.read(&mut out);
            }
            assert_eq!(out, text);
            assert!(receiver.over());
        }
    }
}
