//! Open the two files, move the blocks, and answer signals meanwhile.
use crate::{
    job::{Job, Status, DIRECT},
    stats::{units, Stats},
};
use bu_diag::{file_error, Diagnostics};
use bu_human::Scale;
use bu_nls::Numbers;
use bu_sys::{
    handlers::caught,
    signal::{sigaction, Sigaction, SIGINT, SIGUSR1, SIG_IGN},
};
use std::{
    fs::{File, OpenOptions},
    io::{self, IsTerminal, Read, Seek, SeekFrom, Write},
    os::{
        fd::{AsFd, AsRawFd},
        unix::fs::{FileTypeExt, OpenOptionsExt},
    },
    time::Instant,
};

/// The signals that ask for the statistics so far.
#[cfg(any(target_os = "macos", target_os = "freebsd"))]
const ASKING: [i32; 2] = [SIGUSR1, bu_sys::signal::SIGINFO];
#[cfg(not(any(target_os = "macos", target_os = "freebsd")))]
const ASKING: [i32; 1] = [SIGUSR1];

/// posix_fadvise(2), POSIX_FADV_DONTNEED: these pages will not be used again.
const DROP_CACHE: i32 = 4;
/// Bytes to pass before the cache hears of them again.
const DROP_EVERY: u64 = 1 << 20;
/// EINVAL, which has this number on every system.
const INVALID: i32 = 22;
/// Memory for O_DIRECT begins at a multiple of the device's block. No device
/// has a larger one than a page.
const PAGE: usize = 4096;

/// Something failed, and its message is out.
pub struct Failed;
type Step<T = ()> = Result<T, Failed>;

fn complain(problem: impl AsRef<str>) -> Failed {
    Diagnostics("dd").error(problem.as_ref(), 1);
    Failed
}

/// Memory for one block, at the alignment that direct transfers need.
struct Block {
    bytes: Vec<u8>,
    start: usize,
}
impl Block {
    fn new(size: usize, side: &str) -> Step<Self> {
        let whole = size.checked_add(PAGE);
        let mut trial = Vec::<u8>::new();
        let Some(whole) = whole.filter(|&n| trial.try_reserve_exact(n).is_ok()) else {
            return Err(complain(format!(
                "memory exhausted by {side} buffer of size {size} bytes ({})",
                Numbers::current().text(&units(size as u64, Scale::IecI))
            )));
        };
        drop(trial);
        // The system clears these pages when they are first used.
        let bytes = vec![0; whole];
        let start = bytes.as_ptr().align_offset(PAGE);
        Ok(Self {
            start: if start < PAGE { start } else { 0 },
            bytes,
        })
    }
    fn from(&mut self, at: usize) -> &mut [u8] {
        &mut self.bytes[self.start + at..]
    }
}

struct Signals {
    asked: [u32; ASKING.len()],
    interrupted: u32,
}
impl Signals {
    fn install() -> io::Result<Self> {
        for sig in ASKING {
            sigaction(sig, Some(&Sigaction::counted()), None)?;
        }
        // A shell without job control starts a background command with this
        // signal ignored, and it stays so.
        let mut old = Sigaction::default();
        sigaction(SIGINT, None, Some(&mut old))?;
        if old.handler != SIG_IGN {
            sigaction(SIGINT, Some(&Sigaction::counted()), None)?;
        }
        Ok(Self {
            asked: ASKING.map(caught),
            interrupted: caught(SIGINT),
        })
    }
}

struct Copy<'a> {
    job: &'a Job,
    input: File,
    output: File,
    signals: Signals,
    stats: Stats,
    start: Instant,
    /// How long the last running total is, while its line has no end, and the
    /// second that it was for.
    shown: usize,
    second: u64,
    pending: Block,
    filled: usize,
    /// The last block became a hole.
    hole: bool,
    /// Output goes to the end of the file, wherever the offset is.
    append: bool,
    /// Data went out without O_DIRECT after all, so it has to be synced.
    sync_end: bool,
    /// Record boundaries are independent of input and output block sizes.
    column: usize,
    spaces: usize,
    text: (u8, u8),
    /// Bytes read and written, and how many of them the cache may drop.
    passed: [u64; 2],
    dropped: [u64; 2],
}

impl Copy<'_> {
    /// Print after the end of the line with the running total, if there is one.
    fn print(&mut self, text: &str) {
        if self.shown != 0 {
            self.shown = 0;
            bu_sys::eprintln!();
        }
        bu_sys::eprint!("{text}");
    }
    fn fail(&mut self, problem: impl AsRef<str>) -> Failed {
        self.print("");
        complain(problem)
    }
    fn report(&mut self) {
        let text = self.stats.report(self.start.elapsed(), self.job.status);
        self.print(&text);
    }

    /// Answer the signals that came since the last call.
    fn answer(&mut self) {
        let asked = ASKING.map(caught);
        if asked != self.signals.asked {
            self.signals.asked = asked;
            self.report();
        }
        if caught(SIGINT) != self.signals.interrupted {
            self.report();
            let _ = sigaction(SIGINT, Some(&Sigaction::default()), None);
            let _ = bu_sys::signal::kill(std::process::id() as i32, SIGINT);
        }
    }

    fn progress(&mut self) {
        if self.job.status != Status::Progress {
            return;
        }
        let elapsed = self.start.elapsed();
        if elapsed.as_secs() > self.second {
            self.second = elapsed.as_secs();
            let line = self.stats.transfer(elapsed, true);
            bu_sys::eprint!("\r{line:<0$}", self.shown);
            self.shown = line.len();
        }
    }

    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        loop {
            self.answer();
            match self.input.read(bytes) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => (),
                result => return result,
            }
        }
    }

    /// Write one block. The count is what went out, also before an error.
    fn write(&mut self, bytes: &[u8]) -> (usize, io::Result<()>) {
        let j = self.job;
        if j.oflags.direct && bytes.len() < j.obs {
            // A short block cannot go past the cache.
            if let Err(e) =
                bu_sys::change_status(self.output.as_fd(), 0, DIRECT.unwrap_or_default())
            {
                return (0, Err(e));
            }
            self.sync_end = true;
        }
        self.hole = j.sparse
            && !self.append
            && bytes.iter().all(|&b| b == 0)
            && self
                .output
                .seek(SeekFrom::Current(bytes.len() as i64))
                .is_ok();
        let mut done = if self.hole { bytes.len() } else { 0 };
        while done < bytes.len() {
            self.answer();
            match self.output.write(&bytes[done..]) {
                Ok(0) => return (done, Err(io::ErrorKind::WriteZero.into())),
                Ok(n) => done += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => (),
                Err(e) => return (done, Err(e)),
            }
        }
        let synced = if j.oflags.sync || j.oflags.dsync {
            self.reach_device(j.oflags.sync)
        } else {
            Ok(())
        };
        match synced {
            // A pipe or a terminal has nothing to sync.
            Err(e) if e.kind() == io::ErrorKind::InvalidInput => (),
            Err(e) => return (done, Err(e)),
            Ok(()) => (),
        }
        self.drop_cache(1, done, j.oflags.nocache);
        (done, Ok(()))
    }

    /// Wait until the output is on its device, with its attributes or without.
    fn reach_device(&self, whole: bool) -> io::Result<()> {
        bu_sys::sync_file(&self.output, !whole).map_err(|e| {
            let kind = self.output.metadata().map(|meta| meta.file_type());
            // On macOS a disk is a character device too, /dev/rdisk.
            let disk = |kind: &std::fs::FileType| kind.is_block_device() || cfg!(target_os = "macos") && kind.is_char_device();
            if kind.is_ok_and(|kind| kind.is_file() || disk(&kind)) {
                e
            } else {
                // Systems name this in different ways: there is no device.
                io::Error::from_raw_os_error(INVALID)
            }
        })
    }

    /// Write a block that came in whole.
    fn pass(&mut self, bytes: &[u8]) -> Step {
        let (n, result) = self.write(bytes);
        self.stats.bytes += n as u64;
        match result {
            Ok(()) => {
                self.stats.output.add(n, self.job.obs);
                Ok(())
            }
            Err(e) => Err(self.write_error("error writing", &e)),
        }
    }
    /// Write what has gathered.
    fn flush(&mut self, doing: &str) -> Step {
        let len = std::mem::take(&mut self.filled);
        if len == 0 {
            return Ok(());
        }
        let mut block = std::mem::replace(
            &mut self.pending,
            Block {
                bytes: Vec::new(),
                start: 0,
            },
        );
        let (n, result) = self.write(&block.from(0)[..len]);
        self.pending = block;
        self.stats.bytes += n as u64;
        if n != 0 {
            self.stats.output.add(n, self.job.obs);
        }
        result.map_err(|e| self.write_error(doing, &e))
    }
    fn write_error(&mut self, doing: &str, e: &io::Error) -> Failed {
        self.fail(format!(
            "{doing} {}: {}",
            self.job.output_name(),
            file_error(e)
        ))
    }

    fn push(&mut self, mut bytes: &[u8]) -> Step {
        let size = self.job.obs;
        while !bytes.is_empty() {
            let n = bytes.len().min(size - self.filled);
            self.pending.from(self.filled)[..n].copy_from_slice(&bytes[..n]);
            self.filled += n;
            bytes = &bytes[n..];
            if self.filled == size {
                self.flush("writing to")?
            }
        }
        Ok(())
    }

    fn blanks(&mut self, mut count: usize) -> Step {
        let blanks = [self.text.1; 512];
        while count != 0 {
            let n = count.min(blanks.len());
            self.push(&blanks[..n])?;
            count -= n;
        }
        Ok(())
    }

    fn records(&mut self, bytes: &[u8]) -> Step {
        let width = self.job.cbs;
        let (newline, space) = self.text;
        if self.job.block {
            for &byte in bytes {
                if byte == newline {
                    self.blanks(width.saturating_sub(self.column))?;
                    self.column = 0;
                } else if self.column < width {
                    self.push(&[byte])?;
                    self.column += 1;
                } else if self.column == width {
                    self.stats.truncated += 1;
                    self.column = self.column.saturating_add(1);
                }
            }
        } else if self.job.unblock {
            for &byte in bytes {
                // Delay only spaces that might end the record.
                if byte == space {
                    self.spaces += 1;
                } else {
                    self.blanks(self.spaces)?;
                    self.spaces = 0;
                    self.push(&[byte])?;
                }
                self.column += 1;
                if self.column == width {
                    self.push(&[newline])?;
                    self.column = 0;
                    self.spaces = 0;
                }
            }
        } else {
            self.push(bytes)?;
        }
        Ok(())
    }

    fn file(&mut self, side: usize) -> &mut File {
        match side {
            0 => &mut self.input,
            _ => &mut self.output,
        }
    }
    /// Tell the cache about the bytes that passed on one side.
    fn drop_cache(&mut self, side: usize, n: usize, wanted: bool) {
        self.passed[side] += n as u64;
        if wanted && self.passed[side] - self.dropped[side] >= DROP_EVERY {
            // This is only advice, and a file that takes none is copied anyway.
            let _ = self.drop_passed(side);
        }
    }
    fn drop_passed(&mut self, side: usize) -> io::Result<()> {
        let len = self.passed[side] - self.dropped[side];
        self.dropped[side] = self.passed[side];
        let file = self.file(side);
        let end = file.stream_position()?;
        bu_sys::util::advise(
            file.as_raw_fd(),
            end.saturating_sub(len) as i64,
            len as i64,
            DROP_CACHE,
        )
    }
    /// The rest of nocache. With `count=0` the whole file leaves the cache, and
    /// that this works is then all there is to do.
    fn drop_rest(&mut self) -> Step {
        let j = self.job;
        let sides = [
            (j.iflags.nocache, j.input_name()),
            (j.oflags.nocache, j.output_name()),
        ];
        let mut result = Ok(());
        for (side, (wanted, name)) in sides.into_iter().enumerate() {
            if !wanted {
                continue;
            }
            if j.count.is_some_and(|count| count.n == 0) {
                let file = self.file(side);
                let whole = file.stream_position().and_then(|at| {
                    bu_sys::util::advise(file.as_raw_fd(), at as i64, 0, DROP_CACHE)
                });
                if let Err(e) = whole {
                    result = Err(self.fail(format!(
                        "failed to discard cache for: {name}: {}",
                        file_error(&e)
                    )));
                }
            } else {
                let _ = self.drop_passed(side);
            }
        }
        result
    }

    fn read_error(&mut self, e: &io::Error) -> Failed {
        let problem = format!("error reading {}: {}", self.job.input_name(), file_error(e));
        self.fail(problem)
    }

    /// After a read error, pass over the rest of the block. Nothing would come
    /// of another try where the error is not about one place in the input.
    fn step_over(&mut self, e: &io::Error, rest: usize) -> Step {
        let name = self.job.input_name();
        let fixed = matches!(
            e.kind(),
            io::ErrorKind::IsADirectory | io::ErrorKind::WouldBlock
        ) || self.input.is_terminal();
        let moved = self.input.stream_position().and_then(|before| {
            // Beyond the end of a file, nothing is left to read.
            let meta = self.input.metadata()?;
            let past = meta.is_file() && meta.len() != 0 && before >= meta.len();
            let after = self.input.seek(SeekFrom::Current(rest as i64))?;
            Ok(!fixed && !past && after > before)
        });
        match moved {
            Ok(true) => Ok(()),
            Ok(false) => Err(self.fail(format!("{name}: cannot continue after this error"))),
            Err(e) => Err(self.fail(format!(
                "{name}: cannot continue after this error: {}",
                file_error(&e)
            ))),
        }
    }

    /// Pass over the bytes of `skip=`.
    fn skip(&mut self, block: &mut Block) -> Step {
        let j = self.job;
        if j.skip.n == 0 {
            return Ok(());
        }
        let name = Job::leading_name(&j.input, "standard input");
        let Some(wanted) = Job::offset(j.skip, j.ibs) else {
            return Err(self.fail(format!(
                "{name}: cannot skip: Value too large for defined data type"
            )));
        };
        let short = if let Some(at) = self.jump(wanted) {
            let meta = self.input.metadata();
            meta.is_ok_and(|meta| meta.is_file() && meta.len() != 0 && at > meta.len())
        } else {
            let mut left = wanted;
            while left != 0 {
                let n = left.min(j.ibs as u64) as usize;
                match self.read(&mut block.from(0)[..n]) {
                    Ok(0) => break,
                    Ok(n) => left -= n as u64,
                    Err(e) => return Err(self.read_error(&e)),
                }
            }
            left != 0
        };
        if short && j.status != Status::None {
            self.fail(format!("{name}: cannot skip to specified offset"));
        }
        Ok(())
    }
    /// Move the input's offset, where it has one, and say where it is now.
    fn jump(&mut self, by: u64) -> Option<u64> {
        // Some systems let a terminal's offset move, which skips no input.
        if self.input.is_terminal() {
            return None;
        }
        self.input.seek(SeekFrom::Current(by as i64)).ok()
    }

    /// Advance the output past the blocks of `seek=`.
    fn seek(&mut self) -> Step {
        let j = self.job;
        if j.seek.n == 0 {
            return Ok(());
        }
        let name = Job::leading_name(&j.output, "standard output");
        let Some(by) = Job::offset(j.seek, j.obs) else {
            return Err(self.fail(format!(
                "{name}: cannot seek: Value too large for defined data type"
            )));
        };
        self.output
            .seek(SeekFrom::Current(by as i64))
            .map(|_| ())
            .map_err(|e| self.fail(format!("{name}: cannot seek: {}", file_error(&e))))
    }

    /// Everything between the two files' opening and the final statistics.
    fn run(&mut self, block: &mut Block) -> Step {
        self.skip(block)?;
        self.seek()?;
        let copied = self.blocks(block);
        // What was read before an error still goes out.
        let written = match copied {
            Ok(Ok(())) => self.finish(),
            Ok(Err(Failed)) => self.finish().and(Err(Failed)),
            Err(Failed) => Err(Failed),
        };
        let synced = self.sync();
        let dropped = self.drop_rest();
        written.and(synced).and(dropped)
    }

    /// Copy until the input or the count ends. The outer failure is one of the
    /// output, and the inner one is one of the input.
    fn blocks(&mut self, block: &mut Block) -> Step<Step> {
        let j = self.job;
        let table = j.table();
        let padding = if j.block || j.unblock { b' ' } else { 0 };
        let mut left = j.count.map_or(u64::MAX, |count| count.n);
        let in_bytes = j.count.is_some_and(|count| count.bytes);
        // A block that a pipe cut short counts all the same, which surprises.
        let mut warn = j.plain()
            && !j.iflags.full
            && !in_bytes
            && j.status != Status::None
            && j.count.is_some_and(|count| count.n > 1);
        let mut short = 0;
        let mut odd = None;
        while left > 0 {
            self.progress();
            let want = if in_bytes {
                left.min(j.ibs as u64) as usize
            } else {
                j.ibs
            };
            let mut n = 0;
            let mut error = None;
            while n < want {
                match self.read(&mut block.from(n)[..want - n]) {
                    Ok(0) => break,
                    Ok(more) => n += more,
                    Err(e) => {
                        error = Some(e);
                        break;
                    }
                }
                if !j.iflags.full {
                    break;
                }
            }
            if let Some(e) = &error {
                if !(j.noerror && j.status == Status::None) {
                    self.read_error(e);
                }
                let stop = !j.noerror || {
                    self.report();
                    self.step_over(e, want - n).is_err()
                };
                if stop {
                    if n != 0 {
                        // Only fullblock can hold bytes from before the error.
                        self.stats.input.add(n, j.ibs);
                        if j.pad {
                            block.from(n)[..j.ibs - n].fill(padding);
                            n = j.ibs;
                        }
                        self.convert(&mut block.from(0)[..n], &table, &mut odd)?;
                    }
                    return self.odd(odd).map(|()| Err(Failed));
                }
                if n == 0 && !j.pad {
                    continue;
                }
            } else if n == 0 {
                break;
            }
            if warn && short != 0 && n != 0 {
                warn = false;
                let noun = if short == 1 { "byte" } else { "bytes" };
                self.fail(format!(
                    "warning: partial read ({short} {noun}); suggest iflag=fullblock"
                ));
            }
            short = if n < j.ibs { n } else { 0 };
            self.stats.input.add(n, j.ibs);
            self.drop_cache(0, n, j.iflags.nocache);
            left -= match (in_bytes, &error) {
                (false, _) => 1,
                (true, None) => n as u64,
                (true, Some(_)) => want as u64,
            };
            if j.pad {
                block.from(n)[..j.ibs - n].fill(padding);
                n = j.ibs;
            }
            self.convert(&mut block.from(0)[..n], &table, &mut odd)?;
        }
        self.odd(odd).map(Ok)
    }

    fn convert(
        &mut self,
        mut bytes: &mut [u8],
        table: &Option<[u8; 256]>,
        odd: &mut Option<u8>,
    ) -> Step {
        if self.job.plain() {
            return self.pass(bytes);
        }
        if let Some(table) = table {
            for byte in &mut *bytes {
                *byte = table[*byte as usize];
            }
        }
        if self.job.swab {
            // The pairing continues across odd-sized input records.
            if let Some(b) = odd.take() {
                self.records(&[bytes[0], b])?;
                bytes = &mut bytes[1..]
            }
            if bytes.len() % 2 == 1 {
                *odd = bytes.last().copied();
                let end = bytes.len() - 1;
                bytes = &mut bytes[..end]
            }
            for pair in bytes.chunks_exact_mut(2) {
                pair.swap(0, 1)
            }
        }
        self.records(bytes)
    }
    /// The last byte of an odd number of them has nothing to change with.
    fn odd(&mut self, odd: Option<u8>) -> Step {
        odd.map_or(Ok(()), |b| self.records(&[b]))
    }

    /// End the last record and the last block.
    fn finish(&mut self) -> Step {
        if self.column != 0 {
            if self.job.block {
                self.blanks(self.job.cbs.saturating_sub(self.column))?;
            } else {
                self.push(&[self.text.0])?;
            }
        }
        self.flush("error writing")?;
        if self.hole {
            let grown = self.output.stream_position().and_then(|end| {
                if end > self.output.metadata()?.len() {
                    self.output.set_len(end)?
                }
                Ok(())
            });
            grown.map_err(|e| self.write_error("error writing", &e))?;
        }
        Ok(())
    }

    fn sync(&mut self) -> Step {
        let mut whole = self.job.fsync || self.sync_end;
        if self.job.fdatasync && !whole {
            match self.reach_device(false) {
                Ok(()) => (),
                // What cannot sync only its data may sync everything.
                Err(e) if e.kind() == io::ErrorKind::InvalidInput => whole = true,
                Err(e) => return Err(self.write_error("fdatasync failed for", &e)),
            }
        }
        if whole {
            self.reach_device(true)
                .map_err(|e| self.write_error("fsync failed for", &e))?;
        }
        Ok(())
    }
}

/// The flags that a file has from its opener change with fcntl(2) instead.
fn adopt(file: &File, name: &str, flags: &crate::job::Flags) -> Step {
    let set = flags.open
        & !(bu_sys::OpenFlags::DIRECTORY as i32
            | bu_sys::OpenFlags::NOFOLLOW as i32
            | bu_sys::terminal::O_NOCTTY)
        | if flags.append {
            bu_sys::shell::O_APPEND as i32
        } else {
            0
        };
    let result = if flags.directory && !file.metadata().is_ok_and(|meta| meta.is_dir()) {
        Err(io::ErrorKind::NotADirectory.into())
    } else {
        bu_sys::change_status(file.as_fd(), set, 0).and_then(|now| {
            if now & set == set {
                Ok(())
            } else {
                Err(io::ErrorKind::InvalidInput.into())
            }
        })
    };
    result.map_err(|e| complain(format!("setting flags for {name}: {}", file_error(&e))))
}

fn open_input(j: &Job) -> Step<File> {
    let name = j.input_name();
    let failed = |e: io::Error| complain(format!("failed to open {name}: {}", file_error(&e)));
    let Some(path) = &j.input else {
        // The library puts /dev/null in place of a descriptor that was closed.
        let file = bu_sys::stdin_file()
            .map_err(|e| complain(format!("error reading {name}: {}", file_error(&e))))?;
        adopt(&file, &name, &j.iflags)?;
        return Ok(file);
    };
    OpenOptions::new()
        .read(true)
        .custom_flags(j.iflags.open)
        .open(path)
        .map_err(failed)
}

fn open_output(j: &Job) -> Step<File> {
    let name = j.output_name();
    let failed = |e: io::Error| complain(format!("failed to open {name}: {}", file_error(&e)));
    let Some(path) = &j.output else {
        // The library puts /dev/null in place of a descriptor that was closed.
        bu_sys::stdout_ready().map_err(|e| {
            complain(format!(
                "closing output file 'standard output': {}",
                file_error(&e)
            ))
        })?;
        let file = File::from(io::stdout().as_fd().try_clone_to_owned().map_err(failed)?);
        adopt(&file, &name, &j.oflags)?;
        return Ok(file);
    };
    let keep = if j.notrunc || j.seek.n == 0 {
        Some(0)
    } else {
        Job::offset(j.seek, j.obs)
    };
    let Some(keep) = keep else {
        return Err(complain(format!(
            "offset too large: cannot truncate to a length of seek={} ({}-byte) blocks",
            j.seek.n, j.obs
        )));
    };
    // A skip= that no file can hold copies nothing, so the output stays as it is.
    let cut = !j.notrunc && Job::offset(j.skip, j.ibs).is_some();
    let fresh = cut && j.seek.n == 0;
    let file = OpenOptions::new()
        .write(true)
        .append(j.oflags.append)
        .custom_flags(j.oflags.open)
        .create(!j.nocreat)
        .create_new(j.excl)
        .truncate(fresh && !j.oflags.append)
        .open(path)
        .map_err(failed)?;
    if cut && (keep != 0 || j.oflags.append) {
        let cut = file.metadata().and_then(|meta| {
            if meta.is_file() {
                file.set_len(keep)?
            }
            Ok(())
        });
        cut.map_err(|e| {
            complain(format!(
                "failed to truncate to {keep} bytes in output file {name}: {}",
                file_error(&e)
            ))
        })?;
    }
    Ok(file)
}

pub fn run(j: &Job) -> Step {
    let mut block = Block::new(j.ibs, "input")?;
    let pending = Block::new(j.obs, "output")?;
    let input = open_input(j)?;
    let output = open_output(j)?;
    let append = j.oflags.append
        || bu_sys::change_status(output.as_fd(), 0, 0)
            .is_ok_and(|flags| flags & bu_sys::shell::O_APPEND as i32 != 0);
    let signals = Signals::install().map_err(|e| complain(file_error(&e)))?;
    let mut copy = Copy {
        job: j,
        input,
        output,
        signals,
        stats: Stats::default(),
        start: Instant::now(),
        shown: 0,
        second: 0,
        pending,
        filled: 0,
        hole: false,
        append,
        sync_end: false,
        column: 0,
        spaces: 0,
        text: j.text(),
        passed: [0; 2],
        dropped: [0; 2],
    };
    let result = copy.run(&mut block);
    copy.answer();
    copy.report();
    if j.status != Status::None && bu_sys::stderr().is_err() {
        return Err(Failed);
    }
    result
}
