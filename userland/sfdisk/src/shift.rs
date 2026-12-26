//! --move-data: carry what a partition holds to where its new start is.
use super::*;
use bu_sys::disk::Block;
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    os::{fd::AsFd, unix::fs::FileTypeExt},
    path::PathBuf,
};

/// The bytes that are carried in one step.
const STEP: usize = 1 << 20;

/// Data to be carried: SIZE sectors from sector FROM to sector TO.
pub struct Move {
    node: Vec<u8>,
    number: usize,
    from: usize,
    to: usize,
    size: usize,
    log: Option<PathBuf>,
}

impl Move {
    /// What the change of partition NUMBER from OLD to the one in T asks for. `None` is a
    /// partition that stays where it is. HELD has the parts of the disk that are in use, if
    /// anyone knows. LOG is the value of the option.
    pub fn new(
        path: &[u8],
        number: usize,
        old: &Partition,
        t: &Table,
        held: Option<&[[u64; 2]]>,
        log: Option<&OsStr>,
    ) -> Result<Option<Self>> {
        let Some(p) = t.slots.get(number - 1).and_then(Option::as_ref) else {
            return Ok(None);
        };
        let refuse = |why: &str| Err(Error::other(why));
        if p.size < old.size {
            return refuse("--move-data: the new partition is smaller than the old one; nothing was changed");
        }
        if p.start == old.start {
            return Ok(None);
        }
        if p.extended() {
            return refuse("--move-data: an extended partition does not move");
        }
        // The chain of boot records is read once more when the table is written.
        if t.chain.iter().any(|at| (p.start..p.start + old.size).contains(at)) {
            return refuse("--move-data: a boot record of a logical partition is in the way; nothing was changed");
        }
        let node = node(path, number);
        // Whoever writes to the old place while the data moves loses what is written. The new
        // place can be in use too, by a partition that only the kernel still has.
        let Some(held) = held else {
            return refuse("--move-data: the system does not tell whether the partition is in use; nothing was changed");
        };
        let hit = |start: usize| {
            let [from, to] = [start, start + old.size].map(|n| n as u64 * 512);
            held.iter().any(|&[at, end]| from < end && at < to)
        };
        if hit(old.start) {
            return refuse("--move-data: the partition is in use; nothing was changed");
        }
        if hit(p.start) {
            return refuse("--move-data: the new place is in use; nothing was changed");
        }
        let name = Path::new(OsStr::from_bytes(&node)).file_name().unwrap_or_default().to_owned();
        let log = match log {
            None => None,
            Some(prefix) => {
                let mut file = match prefix == "@default" {
                    false => prefix.to_owned(),
                    true => match std::env::var_os("HOME") {
                        Some(home) => PathBuf::from(home).join("sfdisk").into(),
                        None => return refuse("--move-data: $HOME is not set"),
                    },
                };
                file.push("-");
                file.push(name);
                file.push(".move");
                Some(PathBuf::from(file))
            }
        };
        Ok(Some(Self { node, number, from: old.start, to: p.start, size: old.size, log }))
    }

    /// Tell what is to be moved.
    pub fn show(&self, out: &mut impl Write, no_act: bool) -> Result<()> {
        writeln!(out, "\nData move:{}", if no_act { " (--no-act)" } else { "" })?;
        if let Some(log) = &self.log {
            write!(out, " typescript file: ")?;
            out.write_all(log.as_os_str().as_bytes())?;
            writeln!(out)?
        }
        writeln!(
            out,
            "  start sector: (from/to) {} / {}\n  sectors: {}\n  step size: {STEP} bytes\n",
            self.from, self.to, self.size
        )
    }

    fn failed(&self, e: &Error) -> Error {
        let node = String::from_utf8_lossy(&self.node);
        Error::other(format!("{node}: failed to move data: {}", bu_diag::file_error(e)))
    }

    /// Begin the log, if there is to be one, before anything changes.
    pub fn log(&self) -> Result<Option<File>> {
        let Some(path) = &self.log else {
            return Ok(None);
        };
        let [from, to, size] = [self.from, self.to, self.size].map(|n| n as u64 * 512);
        let begin = || {
            let mut log = File::create(path)?;
            write!(
                log,
                "# sfdisk: Wonderland {}\n# Partition: {}\n# Operation: move data\n# Sector size: 512\n\
                 # Original start offset (sectors/bytes): {}/{from}\n# New start offset (sectors/bytes): {}/{to}\n\
                 # Area size (sectors/bytes): {}/{size}\n# Step size (sectors/bytes): {}/{STEP}\n# Steps: {}\n#\n\
                 # <step>: <from> <to> (step offsets in bytes)\n",
                env!("CARGO_PKG_VERSION"),
                self.number,
                self.from,
                self.to,
                self.size,
                STEP / 512,
                size.div_ceil(STEP as u64),
            )?;
            Ok(Some(log))
        };
        begin().map_err(|e: Error| {
            let why = bu_diag::file_error(&e);
            self.failed(&Error::other(format!("cannot open {}: {why}", path.display())))
        })
    }

    /// Carry the data.
    pub fn carry(&self, f: &mut File, log: Option<File>) -> Result<()> {
        if f.metadata()?.file_type().is_block_device() {
            // The kernel keeps what it read of a disk apart from what a partition wrote, so
            // that could be older. ENOTTY is a kernel that does not.
            if let Err(e) = Block::Flush.apply(f.as_fd()).map(drop) {
                if e.raw_os_error() != Some(25) {
                    return Err(self.failed(&e));
                }
            }
        }
        let place = [self.from, self.to, self.size].map(|n| n as u64 * 512);
        let done = copy(f, log, place).and_then(|()| {
            f.sync_all().map_err(|e| {
                let (why, to) = (bu_diag::file_error(&e), self.to);
                Error::other(format!("{why}; the data may be whole only from sector {to} on, and the table was not changed"))
            })
        });
        done.map_err(|e| self.failed(&e))
    }
}

fn read(disk: &mut (impl Read + Seek), at: u64, data: &mut [u8]) -> Result<()> {
    disk.seek(SeekFrom::Start(at))?;
    disk.read_exact(data)
}
fn write(disk: &mut (impl Write + Seek), at: u64, data: &[u8]) -> Result<()> {
    disk.seek(SeekFrom::Start(at))?;
    disk.write_all(data)
}

/// Carry SIZE bytes from byte FROM to byte TO. Where the two places overlap, no step may
/// write what a later one is to read, so a move to a higher place begins at the end. If the
/// disk fails, the steps are taken back, the last one first.
fn copy(
    disk: &mut (impl Read + Write + Seek),
    mut log: Option<impl Write>,
    [from, to, size]: [u64; 3],
) -> Result<()> {
    let step = STEP as u64;
    // The offset and the length of a step.
    let part = |n: u64| {
        let bytes = step.min(size - n * step);
        let at = if to > from { size - n * step - bytes } else { n * step };
        (at, bytes as usize)
    };
    let mut data = vec![0; STEP];
    for n in 0..size.div_ceil(step) {
        let (at, bytes) = part(n);
        if let Some(Err(e)) = log
            .as_mut()
            .map(|log| writeln!(log, "{:05}: {:>12} {:>12}", n + 1, from + at, to + at))
        {
            if n == 0 {
                return Err(e);
            }
            // Half of the data has moved, and that counts for more than the log.
            let why = bu_diag::file_error(&e);
            paint::warn(&format!("--move-data: the log ends at step {n}, and the move goes on: {why}"))?;
            log = None;
        }
        let data = &mut data[..bytes];
        let had = read(disk, from + at, data);
        let known = had.is_ok();
        let Err(e) = had.and_then(|()| write(disk, to + at, data)) else {
            continue;
        };
        let mut back = || -> Result<()> {
            // The failed write may have gone over a part of its own source.
            if known {
                write(disk, from + at, data)?;
            }
            let mut data = vec![0; STEP];
            for (at, bytes) in (0..n).rev().map(part) {
                read(disk, to + at, &mut data[..bytes])?;
                write(disk, from + at, &data[..bytes])?;
            }
            disk.flush()
        };
        let state = match back() {
            Ok(()) => "what had moved is back in its old place, and nothing was changed".into(),
            Err(again) => format!(
                "it could not be put back either ({}): {n} steps of {STEP} bytes were at the new place, from its {}, and the table was not changed",
                bu_diag::file_error(&again),
                if to > from { "end" } else { "start" },
            ),
        };
        return Err(Error::other(format!("{}; {state}", bu_diag::file_error(&e))));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    /// A disk with a sector that takes no data, and a log with little room.
    struct Broken(Cursor<Vec<u8>>, u64);
    impl Read for Broken {
        fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
            self.0.read(buf)
        }
    }
    impl Seek for Broken {
        fn seek(&mut self, to: SeekFrom) -> Result<u64> {
            self.0.seek(to)
        }
    }
    impl Write for Broken {
        fn write(&mut self, buf: &[u8]) -> Result<usize> {
            let left = self.1.checked_sub(self.0.position()).unwrap_or(u64::MAX);
            match (buf.len() as u64).min(left) {
                0 => Err(Error::from_raw_os_error(5)),
                n => self.0.write(&buf[..n as usize]),
            }
        }
        fn flush(&mut self) -> Result<()> {
            Ok(())
        }
    }
    struct Full(usize);
    impl Write for Full {
        fn write(&mut self, buf: &[u8]) -> Result<usize> {
            self.0 = self.0.checked_sub(buf.len()).ok_or(Error::from_raw_os_error(28))?;
            Ok(buf.len())
        }
        fn flush(&mut self) -> Result<()> {
            Ok(())
        }
    }

    // Three steps and a part of one.
    const SIZE: usize = 7 * STEP / 2;
    fn disk(from: usize) -> Vec<u8> {
        let mut all = vec![0; SIZE + 4 * STEP];
        let data = (0..SIZE).map(|i| (i * 31 + i / 512) as u8);
        all[from..from + SIZE].iter_mut().zip(data).for_each(|(b, v)| *b = v);
        all
    }

    #[test]
    fn data_that_overlaps_its_new_place_arrives_whole() {
        for (from, to) in [(100, 101), (101, 2500), (2500, 2499), (2499, 7)] {
            let (from, to) = (from * 512, to * 512);
            let mut now = Cursor::new(disk(from));
            // A log that is full after the first step costs nothing.
            copy(&mut now, Some(Full(40)), [from, to, SIZE].map(|n| n as u64)).unwrap();
            assert!(now.get_ref()[to..to + SIZE] == disk(from)[from..from + SIZE], "{from} to {to}");
        }
    }

    #[test]
    fn data_goes_back_when_the_disk_fails() {
        // The failing byte is somewhere in the part of the new place that the old one has not.
        for (from, to) in [(STEP, STEP + 512), (STEP, 2 * STEP + 512), (3 * STEP, STEP)] {
            let (low, room) = match to > from {
                true => (from + SIZE, to - from),
                false => (to, from - to),
            };
            for quarter in 0..4 {
                let before = disk(from);
                let bad = (low + room * quarter / 4 + 5) as u64;
                let mut now = Broken(Cursor::new(before.clone()), bad);
                let failed = copy(&mut now, None::<Full>, [from, to, SIZE].map(|n| n as u64));
                assert!(failed.unwrap_err().to_string().ends_with("nothing was changed"));
                assert!(now.0.get_ref()[from..from + SIZE] == before[from..from + SIZE], "{from} to {to}");
            }
        }
        let mut now = Cursor::new(disk(0));
        assert!(copy(&mut now, Some(Full(0)), [0, 512, SIZE as u64]).is_err());
        assert!(now.into_inner() == disk(0));
    }

    #[test]
    fn a_move_needs_a_place_that_nobody_uses() {
        let part = |start, size| Partition {
            start,
            size,
            kind: "83".into(),
            boot: false,
            uuid: bu_part::random().unwrap(),
            name: String::new(),
            attributes: 0,
            entry: None,
        };
        let new = |start, size, held: Option<Vec<[u64; 2]>>| {
            let mut t = Table::new(131072, false).unwrap();
            t.slots[0] = Some(part(start, size));
            Move::new(b"disk", 1, &part(2048, 4096), &t, held.as_deref(), None).map(|m| m.is_some())
        };
        let at = |start: u64| [start * 512, (start + 1) * 512];
        assert!(new(8192, 4096, Some(vec![at(2047), at(6144)])).unwrap());
        for used in [at(6143), at(8192), bu_probe::WHOLE] {
            assert!(new(8192, 4096, Some(vec![used])).is_err(), "{used:?}");
        }
        assert!(new(8192, 4096, None).is_err());
        assert!(new(2048, 2048, Some(Vec::new())).is_err(), "it got smaller");
        assert!(!new(2048, 8192, Some(Vec::new())).unwrap());
    }
}
