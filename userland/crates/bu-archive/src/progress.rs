//! GNU tar 1.35 §§3.7–3.8 and Blocking. Count the uncompressed records
//! between the archive buffer and its filter, independent of short I/O.
use super::*;
mod action;
use action::Action;
use bu_sys::handlers::caught;
use std::cell::Cell;
use std::time::Instant;

#[derive(Default)]
pub struct Progress {
    interval: u64,
    actions: Vec<Action>,
    totals: bool,
    signal: Option<i32>,
    // How many deliveries a report has answered, and each wait by signal.
    reported: Cell<u32>,
    waited: [Cell<u32>; 32],
    start: Option<Instant>,
    pub(super) bytes: Cell<u64>,
    pub skipped: Cell<u64>,
    /// How much the next read takes of an archive that is read in bulk.
    pub(super) run: Cell<usize>,
    /// Whether the archive is a plain file that was opened here, or goes through a filter of
    /// ours, so that its records are nobody else's concern.
    pub(super) own: Cell<bool>,
    /// An archive of cpio goes to a file or a pipe, where nobody sees how much is written at
    /// a time.
    pub(super) whole: Cell<bool>,
    /// The archive goes to /dev/null, where GNU tar does not read the files either, and nothing
    /// else depends on their data.
    pub(super) lost: Cell<bool>,
    // Where the next record starts, and the number of records read before
    // the first one that `bytes` counts.
    next: Cell<u64>,
    before: Cell<Option<u64>>,
}

impl Progress {
    pub fn checkpoint(&mut self, arg: Option<&[u8]>) -> Result<()> {
        // GNU tar, Checkpoints: a leading dot selects the short display.
        let value = arg.unwrap_or(b"10");
        if value.starts_with(b".") {
            self.actions.push(Action::Dot);
        }
        let count = value.strip_prefix(b".").unwrap_or(value);
        self.interval = if count.is_empty() {
            0
        } else {
            digits(count, 10).map_err(|_| {
                bad("--checkpoint value is not an integer\ntar: Error is not recoverable: exiting now")
            })?
        };
        Ok(())
    }

    pub fn totals(&mut self, arg: Option<&[u8]>) -> Result<()> {
        let Some(name) = arg else {
            self.totals = true;
            return Ok(());
        };
        self.signal = Some(Self::signal_number(name)?);
        Ok(())
    }

    fn signal_number(name: &[u8]) -> Result<i32> {
        use bu_sys::signal::*;
        Ok(match name.strip_prefix(b"SIG").unwrap_or(name) {
            b"HUP" => SIGHUP,
            b"QUIT" => SIGQUIT,
            b"INT" => SIGINT,
            b"USR1" => SIGUSR1,
            b"USR2" => SIGUSR2,
            _ => {
                io::stderr().write_all(&[b"tar: Unknown signal name: ", name, b"\n"].concat())?;
                return Err(bad("Error is not recoverable: exiting now"));
            }
        })
    }

    pub fn start(&mut self) -> Result<()> {
        if let Some(sig) = self.signal {
            use bu_sys::signal::{sigaction, Sigaction};
            let action = Sigaction::counted();
            // Resume a system call the request interrupts, as signal(3) does.
            #[cfg(not(target_os = "breenix"))]
            let action = Sigaction {
                flags: bu_sys::signal::SA_RESTART,
                ..action
            };
            sigaction(sig, Some(&action), None)
                .map_err(|_| bad("Cannot install totals signal handler"))?;
        }
        if self.interval != 0 && self.actions.is_empty() {
            self.actions.push(Action::Echo(None));
        }
        self.start_actions()?;
        if self.totals || self.signal.is_some() || !self.actions.is_empty() {
            self.start = Some(Instant::now());
        }
        Ok(())
    }

    pub fn report(&self, writing: bool, finished: bool) -> Result<()> {
        let requested = self.signal.is_some_and(|sig| {
            let count = caught(sig);
            self.reported.replace(count) != count
        });
        if requested || self.totals && finished {
            self.print_total(writing)?;
        }
        Ok(())
    }

    /// The records that an archive that grows was read for count up to here. The end marker
    /// can go on in one more, which GNU tar does not read.
    pub(super) fn found_end(&self, size: u64) {
        if self.before.get().is_some() {
            return;
        }
        self.before.set(Some(self.bytes.get().div_ceil(size)));
        self.next.set(u64::MAX);
    }

    /// The totals count what is written from `end`, in whole records, from the one that holds
    /// it. The checkpoints count on.
    pub(super) fn append(&self, end: u64, size: u64) {
        self.found_end(size);
        self.bytes.set(end % size);
        self.skipped.set(0);
        self.next.set(0);
    }

    fn print_total(&self, writing: bool) -> Result<()> {
        let verb = if writing { "written" } else { "read" };
        writeln!(io::stderr(), "Total bytes {verb}: {}", self.transfer())
    }

    fn transfer(&self) -> String {
        let elapsed = self
            .start
            .map(|start| start.elapsed().as_nanos())
            .unwrap_or(0);
        let bytes = u128::from(self.bytes.get()) + u128::from(self.skipped.get());
        let rate = bytes * 1_000_000_000 / elapsed.max(1);
        let scale = bu_fmt::Scale::IecI;
        format!(
            "{bytes} ({}B, {}B/s)",
            scale.format(bytes),
            scale.format(rate)
        )
    }
}

/// The most that is read or written at once, of an archive whose records nobody sees.
pub const BULK: usize = 1 << 17;

pub struct Records<'a, T> {
    pub inner: T,
    pub options: &'a Options,
    /// Whether nothing asks where a record ends, so that many can be read at once.
    pub bulk: bool,
}

impl Options {
    /// Whether something besides the archive depends on the data of the files: a snapshot, which
    /// counts them as saved, the removal of what was read, the map of a sparse file, or an access
    /// time that is set back.
    pub(super) fn needs_data(&self) -> bool {
        let own = &self.metadata;
        self.snapshot.is_some() || own.remove || self.sparse || own.sets_atime()
    }
    /// Whether nobody can tell how much of the archive is read or written at a time.
    pub(super) fn reads_ahead(&self) -> bool {
        let p = &self.progress;
        let quiet = p.interval == 0 && p.start.is_none() && !self.blocking.full;
        self.tar && quiet && p.own.get() && self.blocking.size < BULK
    }
}

#[test]
fn reblock_standard_input_without_progress() {
    // Reading stdin implies -B. Split a header across two pipe reads.
    let options = Options {
        tar: true,
        archive: b"-".to_vec(),
        ..Options::default()
    };
    let mut input = Records {
        inner: (&b"m"[..]).chain(&[0; 511][..]),
        options: &options,
        bulk: false,
    };
    let mut record = vec![0; options.blocking.size];
    assert_eq!(input.read(&mut record).unwrap(), 512);
    assert_eq!(record[0], b'm');
}

impl<T> Records<'_, T> {
    fn chunk(&self, len: usize, writing: bool) -> Result<usize> {
        let p = &self.options.progress;
        if len == 0 || !self.options.tar {
            return Ok(len);
        }
        let size = self.options.blocking.size;
        let pos = p.bytes.get();
        let offset = (pos % size as u64) as usize;
        // The first record of an archive that grows starts before `pos`.
        if pos >= p.next.get() {
            p.report(writing, false)?;
            let record = pos / size as u64 + 1;
            p.next.set(record * size as u64);
            let record = p.before.get().unwrap_or(0) + record;
            if p.interval != 0 && record % p.interval == 0 {
                self.options.checkpoint_actions(record, writing)?;
            }
        }
        Ok(len.min(size - offset))
    }
}
impl<T: Write> Write for Records<'_, T> {
    fn write(&mut self, data: &[u8]) -> Result<usize> {
        if self.bulk {
            return self.inner.write(data);
        }
        let len = self.chunk(data.len(), true)?;
        let n = self.inner.write(&data[..len])?;
        let bytes = &self.options.progress.bytes;
        bytes.set(bytes.get() + n as u64);
        Ok(n)
    }

    fn flush(&mut self) -> Result<()> {
        self.inner.flush()
    }
}
impl<T: Read> Read for Records<'_, T> {
    fn read(&mut self, data: &mut [u8]) -> Result<usize> {
        let len = if self.bulk {
            // A listing jumps over long members, and then needs only the next header. As long
            // as it does not, each read is longer than the last one.
            let run = &self.options.progress.run;
            let len = run.get().clamp(self.options.blocking.size, BULK);
            run.set(2 * len);
            len.min(data.len())
        } else {
            self.chunk(data.len().min(self.options.blocking.buffer()), false)?
        };
        if !self.options.tar {
            return self.inner.read(&mut data[..len]);
        }
        let p = &self.options.progress;
        let full = self.options.blocking.full
            || self.options.archive == b"-"
            || p.interval != 0
            || p.start.is_some();
        let mut used = 0;
        // GNU tar 1.35, Blocking and Totals. Each requested record counts
        // in full, including a short final record and a separate EOF probe.
        // Coalesce short reads from the format probe and decompressor pipe.
        while used < len {
            match self.inner.read(&mut data[used..len]) {
                Ok(0) => break,
                Ok(n) => {
                    used += n;
                    // Ordinary file reads can stop at a block boundary.
                    // A split block needs another read to distinguish it from EOF.
                    // The member decoder must see the last header on this
                    // volume before a continuation can be checked.
                    if (!full || self.options.volume.multi) && used.is_multiple_of(512) {
                        return Ok(used);
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => p.report(false, false)?,
                Err(e) => return Err(e),
            }
        }
        let size = self.options.blocking.size as u64;
        let charged = if used < len {
            size - p.bytes.get() % size
        } else {
            len as u64
        };
        p.bytes.set(p.bytes.get().saturating_add(charged));
        // A final fragment is not a header or a payload block. A member
        // still missing data will fail its exact read (partial and i-tail).
        if used < len {
            used -= used % 512;
        }
        Ok(used)
    }
}
