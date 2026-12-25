//! Moving the bytes, on a thread of its own so that a reader or a writer
//! that waits does not stop the display.
use crate::{complain, options::Options, UNWRITTEN};
use std::{
    ffi::OsStr,
    fs::{File, Metadata},
    io::{self, Read, Seek, SeekFrom, Write},
    os::{
        fd::AsFd,
        unix::fs::{FileTypeExt, MetadataExt},
    },
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
        Mutex, OnceLock, PoisonError,
    },
    time::{Duration, Instant},
};

pub const BUFFER: usize = 128 * 1024;
/// The longest previous line kept for the display.
const LINE: usize = 4096;

/// What the display sees of a copy.
#[derive(Default)]
pub struct Shared {
    /// Bytes, or items with -l, that were written.
    pub moved: AtomicU64,
    /// Bytes, also with -l.
    pub bytes: AtomicU64,
    /// Bytes read that still wait to be written.
    pub waiting: AtomicU64,
    /// Whether any input could be opened.
    pub opened: AtomicBool,
    pub first: OnceLock<Instant>,
    pub recent: Mutex<Recent>,
}
#[derive(Default)]
pub struct Recent {
    pub bytes: Vec<u8>,
    pub line: Vec<u8>,
    partial: Vec<u8>,
}
impl Recent {
    fn add(&mut self, data: &[u8], keep: usize, item: Option<u8>) {
        if keep > 0 {
            let tail = &data[data.len().saturating_sub(keep)..];
            let old = (self.bytes.len() + tail.len()).saturating_sub(keep);
            self.bytes.drain(..old.min(self.bytes.len()));
            self.bytes.extend_from_slice(tail);
        }
        let Some(item) = item else { return };
        let mut rest = data;
        if let Some(end) = data.iter().rposition(|&b| b == item) {
            let start = data[..end].iter().rposition(|&b| b == item);
            if start.is_some() {
                self.partial.clear();
            }
            self.partial
                .extend_from_slice(&data[start.map_or(0, |s| s + 1)..end]);
            self.line = std::mem::take(&mut self.partial);
            rest = &data[end + 1..];
        }
        let room = LINE.saturating_sub(self.partial.len());
        self.partial
            .extend_from_slice(&rest[..rest.len().min(room)]);
    }
}

/// How much may have been written by now under -L.
struct Limit {
    rate: f64,
    start: Instant,
    used: f64,
}
impl Limit {
    /// Wait until some of so much may be written, and say how much.
    fn take(&mut self, wanted: u64) -> u64 {
        // Twenty portions a second, and no less than one byte or item.
        let portion = (self.rate / 20.).max(1.).min(wanted as f64);
        loop {
            let allowed = self.start.elapsed().as_secs_f64() * self.rate;
            // Time without input is not made up for beyond one second.
            self.used = self.used.max(allowed - self.rate.max(1.));
            let free = allowed - self.used;
            if free >= portion {
                let taken = (free as u64).clamp(1, wanted);
                self.used += taken as f64;
                return taken;
            }
            let wait = Duration::from_secs_f64(((portion - free) / self.rate).max(0.001));
            std::thread::sleep(wait.min(Duration::from_secs(1)));
        }
    }
}

pub struct Copy<'a> {
    options: &'a Options,
    shared: &'a Shared,
    output: Option<File>,
    limit: Option<Limit>,
    /// What -S still lets through.
    left: Option<u64>,
    /// Whether the reader, such as head(1), has enough.
    unread: bool,
    recent: bool,
    /// Whether to flush each write. A pipe or a terminal has nothing to flush.
    sync: bool,
}

impl<'a> Copy<'a> {
    /// None as the output discards the data. A copy into a file on the way
    /// (`staged`) is not slowed down.
    pub fn new(
        options: &'a Options,
        shared: &'a Shared,
        output: Option<File>,
        total: Option<u64>,
        staged: bool,
    ) -> Self {
        let meta = output.as_ref().and_then(|file| file.metadata().ok());
        let stored = meta.is_some_and(|m| m.is_file() || m.file_type().is_block_device());
        Self {
            options,
            shared,
            output,
            limit: options.limit.filter(|_| !staged).map(|rate| Limit {
                rate: rate as f64,
                start: Instant::now(),
                used: 0.,
            }),
            left: total.filter(|_| options.stop),
            unread: false,
            recent: options.last > 0 || options.item.is_some(),
            sync: options.sync && stored,
        }
    }

    pub fn all(&mut self, operands: &[&OsStr]) -> u8 {
        let mut status = 0;
        for operand in operands {
            if self.left == Some(0) {
                break;
            }
            let file = if *operand == "-" {
                standard_input()
            } else {
                File::open(operand)
            };
            status |= match file {
                Ok(file) => self.one(operand, file),
                Err(e) => {
                    complain(&[b"failed to read file: ", operand.as_encoded_bytes()], &e);
                    2
                }
            };
            if self.unread || status & UNWRITTEN != 0 {
                break;
            }
        }
        status
    }

    pub fn one(&mut self, name: &OsStr, mut input: File) -> u8 {
        let meta = input.metadata().ok();
        let onto = self.output.as_ref().and_then(|file| file.metadata().ok());
        if meta.as_ref().zip(onto).is_some_and(|(a, b)| same(a, &b)) {
            refuse(name);
            return 4;
        }
        self.shared.opened.store(true, Relaxed);
        // Whoever reads after this from an input that others share finds all that -S
        // leaves. So many items take at least as many bytes.
        let shared = name == "-" || !meta.is_some_and(|m| m.is_file());
        let shared = shared || self.options.item.is_none();
        let name = if name == "-" {
            OsStr::new("(stdin)")
        } else {
            name
        };
        let mut buffer = vec![0; self.options.buffer.unwrap_or(BUFFER)];
        let mut skip = 1;
        let mut warned = false;
        let mut status = 0;
        loop {
            let left = self.left.filter(|_| shared).map_or(usize::MAX, |left| {
                usize::try_from(left).unwrap_or(usize::MAX)
            });
            let wanted = left.min(buffer.len());
            let count = match input.read(&mut buffer[..wanted]) {
                Ok(0) => return status,
                Ok(count) => {
                    skip = 1;
                    count
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    let end = length(&input).filter(|_| self.options.skip > 0);
                    let at = input.stream_position().ok();
                    let past = match (at, end) {
                        (Some(at), Some(end)) if at < end => {
                            let block = self.options.skip_block.unwrap_or(skip);
                            skip = (skip * 2).min(512);
                            block.min(end - at).min(buffer.len() as u64)
                        }
                        (_, Some(_)) if warned => return status,
                        _ => {
                            complain(&[name.as_encoded_bytes(), b": read failed"], &e);
                            return status | 16;
                        }
                    };
                    if !warned || self.options.skip < 2 {
                        let text = b": warning: read errors detected";
                        complain(&[name.as_encoded_bytes(), text], &e);
                    }
                    warned = true;
                    status |= 16;
                    if input.seek(SeekFrom::Current(past as i64)).is_err() {
                        return status;
                    }
                    let past = past as usize;
                    buffer[..past].fill(0);
                    past
                }
            };
            self.shared.first.get_or_init(Instant::now);
            match self.write(&buffer[..count]) {
                Ok(true) => {}
                Ok(false) => return status,
                Err(e) if e.kind() == io::ErrorKind::BrokenPipe => {
                    self.unread = true;
                    return status;
                }
                Err(e) => {
                    complain(&[b"write failed"], &e);
                    return status | UNWRITTEN;
                }
            }
        }
    }

    /// Whether there is more to copy.
    fn write(&mut self, mut data: &[u8]) -> io::Result<bool> {
        let item = self.options.item;
        self.shared.waiting.store(data.len() as u64, Relaxed);
        while !data.is_empty() {
            let mut units = match item {
                Some(item) => data.iter().filter(|&&b| b == item).count() as u64,
                None => data.len() as u64,
            };
            if let Some(left) = self.left {
                units = units.min(left);
                if left == 0 {
                    self.shared.waiting.store(0, Relaxed);
                    return Ok(false);
                }
            }
            if let Some(limit) = self.limit.as_mut().filter(|_| units > 0) {
                units = limit.take(units);
            }
            let end = match item {
                None => units as usize,
                Some(item) => after(data, item, units, self.left == Some(units)),
            };
            let (now, later) = data.split_at(end);
            self.send(now)?;
            data = later;
            if let Some(left) = &mut self.left {
                *left -= units;
            }
        }
        Ok(self.left != Some(0))
    }

    fn send(&mut self, mut data: &[u8]) -> io::Result<()> {
        while !data.is_empty() {
            let count = match &mut self.output {
                None => data.len(),
                Some(output) => match output.write(data) {
                    Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                    Ok(count) => count,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(e),
                },
            };
            if let Some(output) = self.output.as_ref().filter(|_| self.sync) {
                output.sync_data().or_else(unflushable)?;
            }
            let (written, rest) = data.split_at(count);
            data = rest;
            let units = match self.options.item {
                Some(item) => written.iter().filter(|&&b| b == item).count(),
                None => count,
            };
            self.shared.moved.fetch_add(units as u64, Relaxed);
            self.shared.bytes.fetch_add(count as u64, Relaxed);
            self.shared.waiting.fetch_sub(count as u64, Relaxed);
            if self.recent {
                let mut recent = self
                    .shared
                    .recent
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                recent.add(written, self.options.last, self.options.item);
            }
        }
        Ok(())
    }
}

/// Whether both are one file or one block device. What is written to another kind
/// does not change what is read from it.
pub fn same(a: &Metadata, b: &Metadata) -> bool {
    let block = |m: &Metadata| m.file_type().is_block_device();
    a.is_file() && (a.dev(), a.ino()) == (b.dev(), b.ino())
        || block(a) && block(b) && a.rdev() == b.rdev()
}

pub fn refuse(name: &OsStr) {
    let line = [
        b"pv: input file is output file: ",
        name.as_encoded_bytes(),
        b"\n",
    ]
    .concat();
    let _ = io::stderr().write_all(&line);
}

/// fsync(2) answers so for a file that has no device behind it, which loses
/// nothing. Every other error does.
fn unflushable(e: io::Error) -> io::Result<()> {
    match e.kind() {
        io::ErrorKind::InvalidInput | io::ErrorKind::Unsupported => Ok(()),
        _ => Err(e),
    }
}

/// Where the data ends that holds so many items. What comes after the last
/// item goes along, unless the copy ends with that item.
fn after(data: &[u8], item: u8, count: u64, last: bool) -> usize {
    let mut ends = data.iter().enumerate().filter(|(_, &b)| b == item);
    let end = count
        .checked_sub(1)
        .and_then(|n| ends.nth(n as usize))
        .map_or(0, |(at, _)| at + 1);
    if last || ends.next().is_some() {
        end
    } else {
        data.len()
    }
}

pub fn standard_input() -> io::Result<File> {
    Ok(File::from(bu_sys::stdin()?.as_fd().try_clone_to_owned()?))
}

/// The end of a file or a block device.
fn length(file: &File) -> Option<u64> {
    let meta = file.metadata().ok()?;
    if meta.is_file() {
        return Some(meta.len());
    }
    if !meta.file_type().is_block_device() {
        return None;
    }
    let mut file = file;
    let at = file.stream_position().ok()?;
    let end = file.seek(SeekFrom::End(0)).ok()?;
    file.seek(SeekFrom::Start(at)).ok()?;
    Some(end)
}

/// The bytes, or items, of all the inputs, if each has a size.
pub fn total(o: &Options, operands: &[&OsStr]) -> Option<u64> {
    operands.iter().try_fold(0u64, |sum, operand| {
        let mut file = if *operand == "-" {
            standard_input().ok()?
        } else {
            let kind = std::fs::metadata(operand).ok()?.file_type();
            // Opening a FIFO would wait for a writer.
            if !kind.is_file() && !kind.is_block_device() {
                return None;
            }
            File::open(operand).ok()?
        };
        let end = length(&file)?;
        let at = file.stream_position().unwrap_or(0);
        let Some(item) = o.item else {
            return sum.checked_add(end.saturating_sub(at));
        };
        if *operand == "-" {
            return None;
        }
        let mut count = sum;
        let mut buffer = vec![0; BUFFER];
        loop {
            match file.read(&mut buffer) {
                Ok(0) => return Some(count),
                Ok(n) => count += buffer[..n].iter().filter(|&&b| b == item).count() as u64,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => return None,
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn items_end_where_they_should() {
        assert_eq!(after(b"a\nb\nc", b'\n', 1, false), 2);
        assert_eq!(after(b"a\nb\nc", b'\n', 2, false), 5);
        assert_eq!(after(b"a\nb\nc", b'\n', 2, true), 4);
        assert_eq!(after(b"abc", b'\n', 0, false), 3);
    }

    #[test]
    fn the_last_bytes_and_line_are_kept() {
        let mut recent = Recent::default();
        recent.add(b"one\ntw", 4, Some(b'\n'));
        assert_eq!(
            (&recent.bytes[..], &recent.line[..]),
            (&b"e\ntw"[..], &b"one"[..])
        );
        recent.add(b"o\n", 4, Some(b'\n'));
        assert_eq!(
            (&recent.bytes[..], &recent.line[..]),
            (&b"two\n"[..], &b"two"[..])
        );
        recent.add(b"3\n4\n5", 4, Some(b'\n'));
        assert_eq!(recent.line, b"4");
    }
}
