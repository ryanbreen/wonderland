//! The tests, each over a run of neighboring blocks at a time.
use crate::disk::Disk;
use bu_sys::{Signal, SignalSet};
use std::{
    collections::BTreeSet,
    io::{Error, Result, Write},
    time::Instant,
};

/// How much one transfer moves at most, unless a single block is larger.
const MOST: usize = 16 << 20;

#[derive(Clone, Copy)]
pub enum Pattern {
    Number(u32),
    Random,
}

impl Pattern {
    /// The value without its leading zero bytes, which the test repeats.
    fn bytes(value: &[u8; 4]) -> &[u8] {
        &value[value.iter().position(|&b| b != 0).unwrap_or(3)..]
    }
    pub fn text(self) -> String {
        match self {
            Self::Random => "random pattern".to_owned(),
            Self::Number(n) => {
                let value = n.to_be_bytes();
                let digits = Self::bytes(&value).iter().map(|b| format!("{b:02x}"));
                format!("pattern 0x{}", digits.collect::<String>())
            }
        }
    }
    /// What the test keeps in this block. Random data depends on the block's number, so
    /// that a disk which leads two numbers to one place does not pass.
    fn fill(self, block: u64, seed: u64, out: &mut [u8]) {
        match self {
            Self::Number(n) => {
                let value = n.to_be_bytes();
                let value = Self::bytes(&value);
                for chunk in out.chunks_mut(value.len()) {
                    chunk.copy_from_slice(&value[..chunk.len()]);
                }
            }
            Self::Random => {
                let mut state = seed.wrapping_add(block.wrapping_mul(0x9e37_79b9_7f4a_7c15));
                for chunk in out.chunks_mut(8) {
                    state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
                    let mixed = state ^ (state >> 29);
                    chunk.copy_from_slice(&mixed.to_le_bytes()[..chunk.len()]);
                }
            }
        }
    }
}

/// What a walk over the range does with each block.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Read it, and compare it with the pattern if there is one.
    Read,
    /// Write the pattern.
    Write,
    /// Save it, write the pattern, compare, and put back what was there.
    Restore,
}

/// What is wrong with a block, as the summary counts it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Fault {
    Read,
    Write,
    Compare,
}

pub struct Scan {
    pub disk: Disk,
    pub size: usize,
    pub first: u64,
    pub last: u64,
    /// How many blocks one transfer takes.
    pub batch: usize,
    pub seed: u64,
    /// The blocks that no test touches: those listed, and those found bad.
    pub known: BTreeSet<u64>,
    /// How many bad blocks end a pass. Zero is no limit.
    pub limit: usize,
    /// How many bad blocks this pass has found.
    pub found: usize,
    pub faults: [usize; 3],
    pub progress: bool,
    /// Whether to tell that a pass ends early.
    pub aloud: bool,
    /// Whether a transfer that a listed block cuts short makes the later ones as short. With
    /// a limit, the original's read-only test does that, and a comparison ends only after a
    /// transfer, so its list shows it.
    pub shrinks: bool,
    /// Why a pattern did not reach the disk, although each write of it seemed to.
    pub unwritten: Option<Error>,
}

/// Part of `buffer` that begins where direct transfers need it.
fn aligned(buffer: &mut [u8], len: usize) -> &mut [u8] {
    let start = buffer.as_ptr().align_offset(4096);
    &mut buffer[start..start + len]
}

impl Scan {
    /// Whether the pass has found as many bad blocks as it may.
    pub fn full(&self) -> bool {
        self.limit != 0 && self.found >= self.limit
    }

    /// Take one step over the whole range. False means that it ended early.
    pub fn walk(
        &mut self,
        step: Step,
        pattern: Option<Pattern>,
        out: &mut dyn Write,
    ) -> Result<bool> {
        let batch = self.batch.min((MOST / self.size).max(1)) as u64;
        let mut batch = batch.min(self.last - self.first + 1);
        let room = batch as usize * self.size;
        let mut data = vec![0; room + 4096];
        let mut want = vec![0; if pattern.is_some() { room + 4096 } else { 0 }];
        let mut saved = vec![
            0;
            if step == Step::Restore {
                room + 4096
            } else {
                0
            }
        ];
        if let Some(number @ Pattern::Number(_)) = pattern {
            // The same for every block, so it is made once.
            let (block, rest) = aligned(&mut want, room).split_at_mut(self.size);
            number.fill(0, 0, block);
            rest.chunks_exact_mut(self.size)
                .for_each(|next| next.copy_from_slice(block));
        }
        if step == Step::Read {
            let whole = (self.last - self.first + 1).saturating_mul(self.size as u64);
            self.disk
                .forget(self.first.saturating_mul(self.size as u64), whole);
        }
        let (started, mut shown) = (Instant::now(), None);
        let mut start = self.first;
        while start <= self.last {
            self.show(start, &started, &mut shown)?;
            if self.known.contains(&start) {
                start += 1;
                continue;
            }
            if self.full() {
                if self.aloud {
                    writeln!(bu_sys::messages(), "Too many bad blocks, aborting test")?;
                }
                return Ok(false);
            }
            let end = start.saturating_add(batch).min(self.last + 1);
            let cut = self.known.range(start..end).next().copied();
            let end = cut.unwrap_or(end);
            if cut.is_some() && self.shrinks {
                batch = end - start;
            }
            let count = (end - start) as usize;
            let len = count * self.size;
            let want = match pattern {
                None => &mut [][..],
                Some(_) => &mut aligned(&mut want, room)[..len],
            };
            if let Some(random @ Pattern::Random) = pattern {
                for (i, block) in want.chunks_exact_mut(self.size).enumerate() {
                    random.fill(start + i as u64, self.seed, block);
                }
            }
            let mut bad = vec![None; count];
            let data = aligned(&mut data, len);
            match step {
                Step::Read => self.read(start, data, want, &mut bad),
                Step::Write => self.write(start, want, &mut bad),
                Step::Restore => {
                    self.restore(start, aligned(&mut saved, len), data, want, &mut bad)?;
                }
            }
            self.report(start, &bad, out)?;
            start = end;
        }
        Ok(true)
    }

    fn show(&self, at: u64, started: &Instant, shown: &mut Option<u64>) -> Result<()> {
        let seconds = started.elapsed().as_secs();
        if !self.progress || shown.is_some_and(|before| seconds <= before) {
            return Ok(());
        }
        *shown = Some(seconds);
        let share = (at - self.first) as f64 * 100.0 / (self.last - self.first + 1) as f64;
        let time = match (seconds / 3600, seconds / 60 % 60, seconds % 60) {
            (0, minutes, seconds) => format!("{minutes}:{seconds:02}"),
            (hours, minutes, seconds) => format!("{hours}:{minutes:02}:{seconds:02}"),
        };
        let [r, w, c] = self.faults;
        let line = format!("{share:6.2}% done, {time} elapsed. ({r}/{w}/{c} errors)");
        write!(bu_sys::messages(), "{line}{}", "\x08".repeat(line.len()))
    }

    fn report(&mut self, start: u64, bad: &[Option<Fault>], out: &mut dyn Write) -> Result<()> {
        let faults = bad
            .iter()
            .enumerate()
            .filter_map(|(i, fault)| Some((i, (*fault)?)));
        for (i, fault) in faults {
            // A block that fails to read or write was tried on its own, so the limit
            // holds at once. A comparison is of the whole transfer.
            if fault != Fault::Compare && self.full() {
                break;
            }
            self.faults[fault as usize] += 1;
            self.found += 1;
            let block = start + i as u64;
            self.known.insert(block);
            writeln!(out, "{block}")?;
        }
        if bad.iter().any(Option::is_some) {
            out.flush()?;
        }
        Ok(())
    }

    /// Try all blocks in one transfer, and each on its own if that fails, to find which.
    fn each(
        &self,
        start: u64,
        bad: &mut [Option<Fault>],
        fault: Fault,
        mut transfer: impl FnMut(u64, std::ops::Range<usize>) -> Result<()>,
    ) {
        let size = self.size;
        let at = |i: usize| start.saturating_add(i as u64).saturating_mul(size as u64);
        if bad.iter().all(Option::is_none) && transfer(at(0), 0..bad.len() * size).is_ok() {
            return;
        }
        for (i, bad) in bad.iter_mut().enumerate().filter(|(_, bad)| bad.is_none()) {
            if transfer(at(i), i * size..(i + 1) * size).is_err() {
                *bad = Some(fault);
            }
        }
    }

    fn read(&self, start: u64, data: &mut [u8], want: &[u8], bad: &mut [Option<Fault>]) {
        self.each(start, bad, Fault::Read, |at, part| {
            self.disk.read(at, &mut data[part])
        });
        for (i, want) in want.chunks_exact(self.size).enumerate() {
            if bad[i].is_none() && data[i * self.size..][..self.size] != *want {
                bad[i] = Some(Fault::Compare);
            }
        }
    }

    fn write(&self, start: u64, data: &[u8], bad: &mut [Option<Fault>]) {
        self.each(start, bad, Fault::Write, |at, part| {
            self.disk.write(at, &data[part])
        });
    }

    /// No signal ends the program while the disk holds a pattern in place of its data.
    fn restore(
        &mut self,
        start: u64,
        saved: &mut [u8],
        data: &mut [u8],
        want: &[u8],
        bad: &mut [Option<Fault>],
    ) -> Result<()> {
        // A block that cannot be read is not written.
        self.read(start, saved, &[], bad);
        let kept = bad.iter().map(Option::is_none).collect::<Vec<_>>();
        if !kept.contains(&true) {
            return Ok(());
        }
        let mut signals = SignalSet::default();
        for signal in [Signal::HUP, Signal::INT, Signal::TERM, Signal::QUIT] {
            signals.insert(signal);
        }
        let previous = signals.block()?;
        self.write(start, want, bad);
        let written = self.disk.write_back();
        self.unwritten = self.unwritten.take().or(written.err());
        self.disk
            .forget(start.saturating_mul(self.size as u64), want.len() as u64);
        self.read(start, data, want, bad);
        let mut lost = kept
            .iter()
            .map(|kept| (!kept).then_some(Fault::Read))
            .collect::<Vec<_>>();
        self.write(start, saved, &mut lost);
        let settled = self.disk.write_back();
        previous.restore()?;
        let mut good = false;
        for (i, _) in lost
            .iter()
            .enumerate()
            .filter(|(_, lost)| **lost == Some(Fault::Write))
        {
            let block = start + i as u64;
            writeln!(
                bu_sys::messages(),
                "badblocks: the data of block {block} could not be put back"
            )?;
            good |= bad[i].is_none();
        }
        if good {
            return Err(Error::other(
                "the disk took the test pattern, but not its own data",
            ));
        }
        settled.map_err(|e| {
            let text = bu_diag::file_error(&e);
            Error::other(format!(
                "putting back the data from block {start} on failed: {text}"
            ))
        })
    }
}
