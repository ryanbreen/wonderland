//! What a new file has in common with the receiver's old one, by the sums of the old one's blocks.
use crate::{link::In, say::Quit};
use bu_rsync::{
    data::Head,
    plan::Agreed,
    sums::{self, Running, Strong},
    wire::Source,
};
use std::io::{self, Read};

const NONE: u32 = u32::MAX;
/// The most bytes in one piece.
pub const PIECE: usize = 32_768;

/// The sums of an old file, to look up by the rolling one.
#[derive(Default)]
pub struct Sums {
    pub head: Head,
    /// They may take so many bytes. Without a number there is no limit.
    most: Option<u64>,
    rolling: Vec<u32>,
    strong: Vec<u8>,
    first: Vec<u32>,
    next: Vec<u32>,
    bits: u32,
}
fn slot(rolling: u32, bits: u32) -> usize {
    (rolling.wrapping_mul(0x9e37_79b1) >> (32 - bits)) as usize
}
impl Sums {
    /// MOST is the size of --max-alloc.
    pub fn limited(most: u64) -> Self {
        Self { most: Some(most).filter(|most| *most > 0), ..Self::default() }
    }
    /// Read the sums that follow HEAD.
    pub fn read(&mut self, from: &mut In, head: Head) -> Result<(), Quit> {
        self.head = head;
        self.rolling.clear();
        self.strong.clear();
        if let Some(most) = self.most.filter(|most| head.count as u64 * (16 + head.strong as u64) > *most) {
            let text = format!("[sender] exceeded --max-alloc={most} setting (file=sender.c, line=364)");
            return Err(Quit::saying(22, "util2.c(80)", text));
        }
        for _ in 0..head.count {
            from.get(|r| {
                self.rolling.push(r.int()?.cast_unsigned());
                self.strong.extend_from_slice(r.take(head.strong)?);
                Ok(())
            })?;
        }
        if head.count == 0 {
            return Ok(());
        }
        self.bits = (head.count * 2).next_power_of_two().ilog2().clamp(4, 28);
        self.first.clear();
        self.first.resize(1 << self.bits, NONE);
        self.next.clear();
        self.next.resize(head.count, NONE);
        // The lowest block of those that are alike comes first.
        for (n, rolling) in self.rolling.iter().enumerate().rev() {
            let slot = &mut self.first[slot(*rolling, self.bits)];
            self.next[n] = std::mem::replace(slot, u32::try_from(n).unwrap_or(NONE));
        }
        Ok(())
    }
    pub fn rolling(&self) -> &[u32] {
        &self.rolling
    }
    fn strong(&self, n: usize) -> &[u8] {
        &self.strong[n * self.head.strong..][..self.head.strong]
    }
}

/// What the new file is made of, piece by piece.
pub enum Part<'a> {
    Bytes(&'a [u8]),
    /// A block of the old file, and its bytes.
    Block(usize, &'a [u8]),
}
/// How often blocks were alike.
#[derive(Clone, Copy, Debug, Default)]
pub struct Hits {
    pub matches: u64,
    pub hits: u64,
    pub alarms: u64,
}

/// The end of the new file as it is read, with what was read and is not said yet.
struct Text<'a> {
    file: &'a mut dyn Read,
    bytes: Vec<u8>,
    len: usize,
    ended: bool,
}
impl Text<'_> {
    /// Have as many as N bytes behind AT, if the file has them. What is ahead of KEEP is dropped.
    fn fill(&mut self, at: &mut usize, keep: &mut usize, n: usize) -> io::Result<()> {
        if self.ended || self.len - *at >= n {
            return Ok(());
        }
        self.bytes.copy_within(*keep..self.len, 0);
        self.len -= *keep;
        *at -= *keep;
        *keep = 0;
        while self.len < *at + n {
            // The receiver chose the length of a block, and a short file needs no room for it.
            if self.len == self.bytes.len() {
                self.bytes.resize((self.len * 2).min(*at + n).max(1 << 18), 0);
            }
            match self.file.read(&mut self.bytes[self.len..]) {
                Ok(0) => {
                    self.ended = true;
                    break;
                }
                Ok(n) => self.len += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
}

/// Go through FILE, and tell SAY its parts. IN_PLACE is set if the old file is overwritten by the new one, so
/// that a block can be used only as long as its place is not reached. SUM takes all bytes.
pub fn compare(
    file: &mut dyn Read, sums: &Sums, a: &Agreed, in_place: bool, sum: &mut Running, hits: &mut Hits,
    say: &mut dyn FnMut(Part<'_>) -> Result<(), Quit>,
) -> Result<io::Result<()>, Quit> {
    let head = sums.head;
    let strong = Strong::new(a);
    let mut text = Text { file, bytes: Vec::new(), len: 0, ended: false };
    // Where the bytes begin that were not said yet, and where a block is looked for.
    let (mut from, mut at) = (0_usize, 0_usize);
    // The place of `from` in the new file.
    let mut place = 0_u64;
    let mut wanted = 0_usize;
    let mut fresh = true;
    let length = u32::try_from(head.block).unwrap_or(u32::MAX);
    let (mut low, mut high) = (0_u32, 0_u32);
    loop {
        if let Err(e) = text.fill(&mut at, &mut from, head.block + 1) {
            return Ok(Err(e));
        }
        let left = text.len - at;
        let size = left.min(head.block);
        // A short piece at the end can only be the last block.
        if size == 0 || size < head.block && size != head.rest {
            break;
        }
        if fresh {
            let rolling = sums::rolling(&text.bytes[at..at + size]);
            (low, high) = (rolling & 0xffff, rolling >> 16);
            fresh = false;
        }
        let rolling = low & 0xffff | high << 16;
        let block = &text.bytes[at..at + size];
        let mut found = None;
        let here = place + (at - from) as u64;
        let mut known: Option<Vec<u8>> = None;
        let mut fits = |n: usize, hits: &mut Hits| {
            if sums.rolling[n] != rolling || head.length(n) != size {
                return false;
            }
            if in_place && (n * head.block) as u64 != here && ((n * head.block) as u64) < here {
                return false;
            }
            hits.hits += 1;
            let mine = known.get_or_insert_with(|| strong.of(block));
            let yes = mine[..head.strong] == *sums.strong(n);
            hits.alarms += u64::from(!yes);
            yes
        };
        // The block behind the last one is the likeliest.
        if wanted < head.count && fits(wanted, hits) {
            found = Some(wanted);
        } else {
            let mut n = sums.first[slot(rolling, sums.bits)];
            while n != NONE {
                if fits(n as usize, hits) {
                    found = Some(n as usize);
                    // In its own place a block needs no writing.
                    if !in_place || (n as usize * head.block) as u64 == here {
                        break;
                    }
                }
                n = sums.next[n as usize];
            }
        }
        if let Some(n) = found {
            if at > from {
                sum.add(&text.bytes[from..at]);
                say(Part::Bytes(&text.bytes[from..at]))?;
            }
            sum.add(block);
            say(Part::Block(n, block))?;
            hits.matches += 1;
            place = here + size as u64;
            at += size;
            from = at;
            wanted = n + 1;
            fresh = true;
            continue;
        }
        if size < head.block || left == size {
            // The window gets shorter only once, for the last block.
            if left == size && head.rest != 0 && size > head.rest {
                at += size - head.rest;
                fresh = true;
                if at - from >= PIECE {
                    flush(&mut text, &mut from, at, &mut place, sum, say)?;
                }
                continue;
            }
            break;
        }
        // Only a whole block gets here, so that its length is always the same.
        let signed = |b: u8| i32::from(b.cast_signed()).cast_unsigned();
        let (old, new) = (signed(text.bytes[at]), signed(text.bytes[at + size]));
        low = low.wrapping_sub(old).wrapping_add(new);
        high = high.wrapping_sub(old.wrapping_mul(length)).wrapping_add(low);
        at += 1;
        if at - from >= PIECE {
            flush(&mut text, &mut from, at, &mut place, sum, say)?;
        }
    }
    let end = text.len;
    flush(&mut text, &mut from, end, &mut place, sum, say)?;
    Ok(Ok(()))
}
fn flush(
    text: &mut Text<'_>, from: &mut usize, to: usize, place: &mut u64, sum: &mut Running,
    say: &mut dyn FnMut(Part<'_>) -> Result<(), Quit>,
) -> Result<(), Quit> {
    for part in text.bytes[*from..to].chunks(PIECE) {
        sum.add(part);
        say(Part::Bytes(part))?;
    }
    *place += (to - *from) as u64;
    *from = to;
    Ok(())
}
