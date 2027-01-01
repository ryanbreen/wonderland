//! --move-data: carry what a partition holds to where its new start is.
use super::*;
use bu_probe::{Held, Known};
use bu_sys::{
    disk::Block,
    signal::{real_time, sigaction, Sigaction, SIGPIPE, SIGXFSZ},
    Signal, SignalSet,
};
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
    /// The bytes of a sector.
    sector: usize,
    from: usize,
    to: usize,
    size: usize,
    /// The sectors of the partition in its new place, which can be more.
    room: usize,
    log: Option<PathBuf>,
}

impl Move {
    /// What the change of partition NUMBER from OLD to the one in T asks for. `None` is a
    /// partition that stays where it is. LOG is the value of the option.
    pub fn new(
        path: &[u8],
        number: usize,
        old: &Partition,
        t: &Table,
        log: Option<&OsStr>,
    ) -> Result<Option<Self>> {
        let Some(p) = t.slots.get(number - 1).and_then(Option::as_ref) else {
            return Ok(None);
        };
        if p.size < old.size {
            return refuse("--move-data: the new partition is smaller than the old one; nothing was changed");
        }
        if p.start == old.start {
            return Ok(None);
        }
        if t.is_outer(p) {
            return refuse("--move-data: an extended partition does not move");
        }
        // The chain of boot records is read once more when the table is written.
        if t.chain.iter().any(|at| (p.start..p.start + p.size).contains(at)) {
            return refuse("--move-data: a boot record of a logical partition is in the way; nothing was changed");
        }
        let node = node(path, number);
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
        let (from, to, size, room) = (old.start, p.start, old.size, p.size);
        Ok(Some(Self { node, number, sector: t.sector, from, to, size, room, log }))
    }

    /// Refuse a move from or to a place that is in use, by what is known right before the first
    /// write. Whoever writes to the old place while the data moves loses what is written, and
    /// the new place can be in use too, by a partition that only the kernel still has.
    pub fn need_free(&self, held: Option<Held>) -> Result<Held> {
        let Some(held) = held else {
            return refuse("--move-data: the system does not tell whether the partition is in use; nothing was changed");
        };
        let hit = |start: usize, size: usize| {
            let [from, to] = [start, start + size].map(|n| (n * self.sector) as u64);
            held.parts.iter().any(|&[at, end]| from < end && at < to)
        };
        if hit(self.from, self.size) {
            return refuse("--move-data: the partition is in use; nothing was changed");
        }
        if hit(self.to, self.room) {
            return refuse("--move-data: the new place is in use; nothing was changed");
        }
        Ok(held)
    }

    /// Have the kernel drop the partition before its data moves, when another one of the disk is
    /// in use, so that nobody can mount it until the kernel has it in its new place.
    pub fn drop_old(&self, held: &mut Held, f: &File) -> Result<Vec<Known>> {
        let from = (self.from * self.sector) as u64;
        held.forget(f, |[at, _]| at == from).or_else(|(_, e)| {
            let why = bu_diag::file_error(&e);
            refuse(&format!("--move-data: the kernel does not drop the partition: {why}; nothing was changed"))
        })
    }

    /// The bytes of the disk that the data goes to, and their end.
    pub fn new_place(&self) -> [u64; 2] {
        [self.to, self.to + self.size].map(|n| (n * self.sector) as u64)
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

    /// What it means that the table cannot be written once the data has moved.
    pub fn stranded(&self, e: &Error) -> Error {
        let (node, to) = (String::from_utf8_lossy(&self.node), self.to);
        let why = bu_diag::file_error(e);
        Error::other(format!("{node}: the data is in its new place, from sector {to} on, but the partition table could not be written: {why}"))
    }

    /// Begin the log, if there is to be one, before anything changes.
    pub fn log(&self) -> Result<Option<File>> {
        let Some(path) = &self.log else {
            return Ok(None);
        };
        let sector = self.sector;
        let [from, to, size] = [self.from, self.to, self.size].map(|n| (n * sector) as u64);
        let begin = || {
            let mut log = File::create(path)?;
            // A pipe that nobody reads would stop the move halfway.
            if !log.metadata()?.is_file() {
                return Err(Error::other("Not a regular file"));
            }
            write!(
                log,
                "# sfdisk: Wonderland {}\n# Partition: {}\n# Operation: move data\n# Sector size: {sector}\n\
                 # Original start offset (sectors/bytes): {}/{from}\n# New start offset (sectors/bytes): {}/{to}\n\
                 # Area size (sectors/bytes): {}/{size}\n# Step size (sectors/bytes): {}/{STEP}\n# Steps: {}\n#\n\
                 # <step>: <from> <to> (step offsets in bytes)\n",
                env!("CARGO_PKG_VERSION"),
                self.number,
                self.from,
                self.to,
                self.size,
                STEP / sector,
                size.div_ceil(STEP as u64),
            )?;
            Ok(Some(log))
        };
        begin().map_err(|e: Error| {
            let why = bu_diag::file_error(&e);
            self.failed(&Error::other(format!("cannot open {}: {why}", path.display())))
        })
    }

    /// Carry the data. The result is what the log is lacking, for a report at the end.
    pub fn carry(&self, f: &mut File, log: Option<File>, settles: bool) -> Result<Option<String>> {
        if f.metadata()?.file_type().is_block_device() {
            // The kernel keeps what it read of a disk apart from what a partition wrote, so
            // that could be older. ENOTTY is a kernel that does not.
            if let Err(e) = Block::Flush.apply(f.as_fd()).map(drop) {
                if e.raw_os_error() != Some(25) {
                    return Err(self.failed(&e));
                }
            }
        }
        let place = [self.from, self.to, self.size].map(|n| (n * self.sector) as u64);
        copy(f, log, place, settles).map_err(|e| self.failed(&e))
    }
}

fn refuse<T>(why: &str) -> Result<T> {
    Err(Error::other(why))
}

/// As long as this lives, no signal ends the program, but for one that nothing can hold back.
/// Those that came end it after that. A reader that has gone, and a file that got too long, are
/// errors of the write.
pub struct Steady {
    blocked: SignalSet,
    ignored: [(i32, Sigaction); 2],
}
impl Steady {
    pub fn new() -> Result<Self> {
        // The others are the faults of the program itself, what only stops it, and the two that
        // are ignored, which would wait and end it all the same if they were blocked too.
        const LEFT: [Signal; 16] = [
            Signal::PIPE,
            Signal::XFSZ,
            Signal::ILL,
            Signal::TRAP,
            Signal::ABRT,
            Signal::BUS,
            Signal::FPE,
            Signal::SEGV,
            Signal::SYS,
            Signal::KILL,
            Signal::STOP,
            Signal::TSTP,
            Signal::TTIN,
            Signal::TTOU,
            Signal::CONT,
            Signal::CHLD,
        ];
        let mut ignored = [SIGPIPE, SIGXFSZ].map(|number| (number, Sigaction::default()));
        for (number, old) in &mut ignored {
            sigaction(*number, Some(&Sigaction::ignore()), Some(old))?;
        }
        let mut all = SignalSet::default();
        let numbers = (1..32).chain(real_time());
        let ends = numbers.filter_map(Signal::from_number).filter(|s| !LEFT.contains(s));
        ends.for_each(|signal| all.insert(signal));
        Ok(Self {
            blocked: all.block()?,
            ignored,
        })
    }
}
impl Drop for Steady {
    fn drop(&mut self) {
        for (number, old) in &self.ignored {
            let _ = sigaction(*number, Some(old), None);
        }
        let _ = self.blocked.restore();
    }
}

/// A disk that data is carried on.
trait Disk: Read + Write + Seek {
    /// Have all that was written on the disk itself, or tell that it did not get there.
    fn settle(&mut self) -> Result<()>;
    fn read_at(&mut self, at: u64, data: &mut [u8]) -> Result<()> {
        self.seek(SeekFrom::Start(at))?;
        self.read_exact(data)
    }
    fn write_at(&mut self, at: u64, data: &[u8]) -> Result<()> {
        self.seek(SeekFrom::Start(at))?;
        self.write_all(data)
    }
}
impl Disk for File {
    fn settle(&mut self) -> Result<()> {
        self.sync_data()
    }
}

/// Carry SIZE bytes from byte FROM to byte TO. Where the two places overlap, no step may
/// write what a later one is to read, so a move to a higher place begins at the end.
///
/// Only the disk can end this halfway, and then the steps are taken back, the last one first.
/// The kernel tells of a write that failed only when the disk is to settle, so no step goes
/// over data whose copy has not settled yet. With SETTLES, each one waits for that. The result
/// is what the log is lacking.
fn copy(
    disk: &mut impl Disk,
    mut log: Option<impl Write>,
    [from, to, size]: [u64; 3],
    settles: bool,
) -> Result<Option<String>> {
    let step = STEP as u64;
    // The offset and the length of a step.
    let part = |n: u64| {
        let bytes = step.min(size - n * step);
        let at = if to > from { size - n * step - bytes } else { n * step };
        (at, bytes as usize)
    };
    let apart = from.abs_diff(to);
    // So many steps in a row touch nothing that one of them has read, but for its own source.
    let window = if settles { 1 } else { (apart / step).max(1) };
    let steps = size.div_ceil(step);
    let (mut data, mut spare) = (vec![0; STEP], vec![0; STEP]);
    let mut missing = None;
    // The steps before this one have settled in the new place.
    let mut safe = 0;
    for n in 0..steps {
        let (at, bytes) = part(n);
        let data = &mut data[..bytes];
        if missing.is_none() {
            let line = format!("{:05}: {:>12} {:>12}\n", n + 1, from + at, to + at);
            if let Some(Err(e)) = log.as_mut().map(|log| log.write_all(line.as_bytes())) {
                missing = Some(format!("the log ends at step {n}: {}", bu_diag::file_error(&e)));
            }
        }
        let had = disk.read_at(from + at, data);
        let known = had.is_ok();
        let last = n + 1 == steps || n + 1 - safe == window;
        let done = had
            .and_then(|()| disk.write_at(to + at, data))
            .and_then(|()| if last { disk.settle() } else { Ok(()) });
        let Err(e) = done else {
            if last {
                safe = n + 1;
            }
            continue;
        };
        // What has not settled is still whole in its old place, but a short move goes over a
        // part of its own source, and that is here.
        let own = known && apart < step;
        let state = if !own && (safe == 0 || apart >= size) {
            "the data is still in its old place".into()
        } else {
            let mut left = safe;
            let mut back = || -> Result<()> {
                if own {
                    disk.write_at(from + at, data)?;
                }
                while left > 0 {
                    let (at, bytes) = part(left - 1);
                    disk.read_at(to + at, &mut spare[..bytes])?;
                    disk.write_at(from + at, &spare[..bytes])?;
                    left -= 1;
                }
                disk.settle()
            };
            match back() {
                Ok(()) => "what had moved is back in its old place".into(),
                Err(again) => {
                    let why = bu_diag::file_error(&again);
                    let end = if to > from { "end" } else { "start" };
                    let place = match left {
                        0 => "what was put back may not have reached the disk".into(),
                        left => format!("{left} steps of {STEP} bytes are at the new place, from its {end}, and the rest is at the old one as far as the disk took it"),
                    };
                    format!("it could not be put back either ({why}): {place}")
                }
            }
        };
        let why = bu_diag::file_error(&e);
        return Err(Error::other(format!("{why}; {state}, and the partition table was not changed")));
    }
    Ok(missing)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, io::Cursor, rc::Rc};

    /// A disk with a byte that takes no data. LATE is a kernel that tells so only when the disk
    /// is to settle, once, and has lost what it was to write.
    struct Broken {
        disk: Cursor<Vec<u8>>,
        bad: u64,
        late: bool,
        failed: bool,
        settled: Rc<Cell<bool>>,
    }
    impl Broken {
        fn new(disk: Vec<u8>, bad: u64, late: bool) -> Self {
            let (disk, settled) = (Cursor::new(disk), Rc::default());
            Self { disk, bad, late, failed: false, settled }
        }
    }
    impl Read for Broken {
        fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
            self.disk.read(buf)
        }
    }
    impl Seek for Broken {
        fn seek(&mut self, to: SeekFrom) -> Result<u64> {
            self.disk.seek(to)
        }
    }
    impl Write for Broken {
        fn write(&mut self, buf: &[u8]) -> Result<usize> {
            self.settled.set(false);
            let left = self.bad.checked_sub(self.disk.position()).unwrap_or(u64::MAX);
            if self.late && left < buf.len() as u64 {
                self.failed = true;
                return self.disk.write(&vec![0xee; buf.len()]);
            }
            match (buf.len() as u64).min(left) {
                0 => Err(Error::from_raw_os_error(5)),
                n => self.disk.write(&buf[..n as usize]),
            }
        }
        fn flush(&mut self) -> Result<()> {
            Ok(())
        }
    }
    impl Disk for Broken {
        fn settle(&mut self) -> Result<()> {
            self.settled.set(true);
            match std::mem::take(&mut self.failed) {
                true => Err(Error::from_raw_os_error(5)),
                false => Ok(()),
            }
        }
    }
    /// A log with little room.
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

    /// The log has room for one step, or for none, and the move ends all the same.
    #[test]
    fn data_that_overlaps_its_new_place_arrives_whole() {
        for (from, to) in [(100, 101), (101, 2500), (2500, 2499), (2499, 7), (0, 8000)] {
            let (from, to) = (from * 512, to * 512);
            for room in [40, 0] {
                let mut now = Broken::new(disk(from), u64::MAX, false);
                let missing = copy(&mut now, Some(Full(room)), [from, to, SIZE].map(|n| n as u64), false);
                let text = format!("the log ends at step {}: ", room / 40);
                assert!(missing.unwrap().unwrap().starts_with(&text));
                assert!(now.settled.get());
                let now = now.disk.into_inner();
                assert!(now[to..to + SIZE] == disk(from)[from..from + SIZE], "{from} to {to}");
            }
        }
    }

    #[test]
    fn data_goes_back_when_the_disk_fails() {
        // The failing byte is somewhere in the part of the new place that the old one has not.
        for (from, to) in [(STEP, STEP + 512), (STEP, 2 * STEP + 512), (3 * STEP, STEP), (0, 4 * STEP)] {
            let (low, room) = match to > from {
                true => ((from + SIZE).max(to), to - from),
                false => (to, from - to),
            };
            for (quarter, late) in (0..8).map(|n| (n / 2, n % 2 == 0)) {
                let before = disk(from);
                let bad = (low + room.min(SIZE) * quarter / 4 + 5) as u64;
                let mut now = Broken::new(before.clone(), bad, late);
                let failed = copy(&mut now, None::<Full>, [from, to, SIZE].map(|n| n as u64), quarter % 2 == 0);
                let text = failed.unwrap_err().to_string();
                assert!(text.ends_with(" old place, and the partition table was not changed"), "{text}");
                assert!(now.settled.get() || text.contains("still"), "{text}");
                let now = now.disk.into_inner();
                assert!(now[from..from + SIZE] == before[from..from + SIZE], "{from} to {to}: {text}");
            }
        }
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
            let mut t = Table::new(131072, Scheme::Dos, 512).unwrap();
            t.slots[0] = Some(part(start, size));
            let found = Move::new(b"disk", 1, &part(2048, 4096), &t, None)?;
            let held = held.map(|parts| {
                let mut held = Held::default();
                held.parts = parts;
                held
            });
            found.map(|m| m.need_free(held).map(drop)).transpose().map(|m| m.is_some())
        };
        let at = |start: u64| [start * 512, (start + 1) * 512];
        assert!(new(8192, 4096, Some(vec![at(2047), at(6144)])).unwrap());
        for used in [at(6143), at(8192), bu_probe::WHOLE] {
            assert!(new(8192, 4096, Some(vec![used])).is_err(), "{used:?}");
        }
        // A partition that also grows needs all of its new place.
        assert!(new(8192, 4096, Some(vec![at(12288)])).unwrap());
        assert!(new(8192, 4097, Some(vec![at(12288)])).is_err());
        assert!(new(8192, 4096, None).is_err());
        assert!(new(2048, 2048, Some(Vec::new())).is_err(), "it got smaller");
        assert!(!new(2048, 8192, None).unwrap(), "it stays");
    }

    /// Ctrl-C during a move waits for its end, and so does the end of a reader.
    #[test]
    fn signals_wait_for_the_end_of_a_move() {
        let before = SignalSet::current().unwrap();
        let steady = Steady::new().unwrap();
        let now = SignalSet::current().unwrap();
        for signal in [Signal::INT, Signal::HUP, Signal::TERM, Signal::QUIT, Signal::USR1] {
            assert!(now.contains(signal), "{signal:?}");
        }
        for signal in [Signal::SEGV, Signal::PIPE, Signal::XFSZ] {
            assert!(!now.contains(signal), "{signal:?}");
        }
        drop(steady);
        assert_eq!(SignalSet::current().unwrap(), before);
    }
}
