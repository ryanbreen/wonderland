//! Streaming archive records. Names are Unix bytes through selection,
//! rewriting, and descriptor-relative extraction.
#![forbid(unsafe_code)]
mod args;
mod cpio;
mod create;
mod display;
mod extract;
mod filter;
mod ignore;
mod names;
mod progress;
mod reporting;
mod selection;
mod standard;
mod tar;
mod unpack;
mod way;
pub mod zip;

use args::Options;
use io::Result;
use standard::Stdout;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::process::ExitCode;

use bu_sys::accounts::Table;
use bu_walk::far;
// cpio(5) kinds and the native stat(2) bits agree on the supported targets.
use bu_sys::{
    S_IFBLK as BLOCK, S_IFCHR as CHAR, S_IFDIR as DIR, S_IFIFO as FIFO, S_IFLNK as SYM,
    S_IFMT as TYPE, S_IFREG as FILE, S_IFSOCK as SOCKET,
};
// Local limits, independent of untrusted sizes. Payloads stream separately.
const PATH_LIMIT: usize = 4096;
/// A name in a tar archive, which can be longer than what one call takes (`far`).
const NAME_LIMIT: usize = 1 << 16;
const EXT_LIMIT: usize = 1024 * 1024;
const MAX_SPANS: usize = 65536;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Format {
    Gnu,
    Ustar,
    V7,
    Pax,
    Newc,
    Crc,
    Odc,
    Bin,
    /// odc and bin as HP-UX writes them.
    Hpodc,
    Hpbin,
}
impl Format {
    /// Whether cpio writes this format as members of tar.
    fn is_tar(self) -> bool {
        matches!(self, Self::Ustar | Self::V7)
    }
    fn align(self) -> u64 {
        match self {
            Self::Newc | Self::Crc => 4,
            Self::Odc | Self::Hpodc => 1,
            Self::Bin | Self::Hpbin => 2,
            _ => 512,
        }
    }
}
type Identity = (u64, u64);
#[derive(Default)]
struct Entry {
    has_xattrs: bool,
    xattrs: Vec<tar::xattrs::Attribute>,
    labels: tar::acls::Labels,
    tar_format: &'static str,
    atime: Option<(i64, i64)>,
    ctime: Option<(i64, i64)>,
    header_block: u64,
    name: Vec<u8>,
    link: Vec<u8>,
    hard: bool,
    mode: u32,
    uid: u32,
    gid: u32,
    user: Vec<u8>,
    group: Vec<u8>,
    /// The names of a tar header that say who owns the member, whatever the numbers are,
    /// where they are not `user` and `group`.
    accounts: [Option<Vec<u8>>; 2],
    mtime: (i64, i64),
    /// The file's time where --mtime gives the archive another. Listings show this one.
    own_time: Option<(i64, i64)>,
    /// The type letter of a tar member that is read as a file but is not a plain one:
    /// M for the rest of a file from an earlier volume, 7, or an unknown type.
    letter: Option<u8>,
    /// Where the rest of a file from an earlier volume starts in it.
    offset: u64,
    precise_time: bool,
    dumpdir: Option<Vec<u8>>,
    /// The name that the archive has for a directory with an inventory.
    given: Vec<u8>,
    // Source access and change times for pax and incremental archives.
    times: Option<[(i64, i64); 2]>,
    id: Identity,
    nlink: u64,
    rdev: u64,
    size: u64,
    stored: u64,
    spans: Option<Vec<(u64, u64)>>,
    check: Option<u32>,
}
impl Entry {
    /// The names that say who owns a member of tar. An empty one leaves it to the number.
    fn owners(&self) -> [&[u8]; 2] {
        let [user, group] = &self.accounts;
        [
            user.as_ref().unwrap_or(&self.user),
            group.as_ref().unwrap_or(&self.group),
        ]
    }
    fn kind(&self) -> u32 {
        self.mode & TYPE
    }
    fn validate(&self) -> Result<()> {
        if self.name.is_empty()
            || self.name.len() > NAME_LIMIT
            || self.link.len() > NAME_LIMIT
            || self.name.contains(&0)
            || self.link.contains(&0)
            || self.size > i64::MAX as u64
            || (self.kind() != FILE || self.hard) && self.stored != 0
        {
            return Err(bad("invalid archive member"));
        }
        self.sparse_map()
    }
    /// Check that the parts of a sparse file are in order, and use all of its data.
    fn sparse_map(&self) -> Result<()> {
        if let Some(spans) = &self.spans {
            let mut end = 0;
            let mut left = self.stored;
            for &(off, len) in spans {
                if off < end || off > self.size || len > self.size - off || len > left {
                    return Err(bad("invalid sparse extent"));
                }
                end = off + len;
                left -= len;
            }
            if left != 0 {
                return Err(bad("incomplete sparse map"));
            }
        }
        Ok(())
    }
}
fn path(b: &[u8]) -> &Path {
    Path::new(std::ffi::OsStr::from_bytes(b))
}
fn bad(s: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, s)
}

/// A failure whose message is already on stderr. Only the exit status is left.
#[derive(Debug)]
struct Reported;
impl std::fmt::Display for Reported {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("already reported")
    }
}
impl std::error::Error for Reported {}
/// Write `lines` to stderr in the reference's form.
fn report(lines: &[&[u8]]) -> io::Error {
    let _ = io::stderr().write_all(&lines.concat());
    io::Error::other(Reported)
}
/// The last line of tar when each error has been reported.
const FAILED: &str = "Exiting with failure status due to previous errors";
/// Whether stderr already has the message of an error.
fn told(err: &io::Error) -> bool {
    err.get_ref()
        .is_some_and(|e| e.is::<Reported>() || e.to_string() == FAILED)
}
/// Whether an error ends the command, whatever else is left to do.
fn fatal(err: &io::Error) -> bool {
    err.kind() == io::ErrorKind::BrokenPipe
        || err.get_ref().is_some_and(|e| {
            let text = e.to_string();
            text.ends_with("exiting now")
                || text == "stdout: write error"
                || text.starts_with("write error: ")
        })
}
/// The text for a failure that ends the command, unless stderr already has it.
fn reason(err: &io::Error) -> Option<String> {
    let told = err.get_ref().is_some_and(|e| e.is::<Reported>());
    (!told).then(|| bu_diag::file_error(err))
}
fn digits(s: &[u8], base: u32) -> Result<u64> {
    // So many digits always fit.
    if (1..=12).contains(&s.len()) {
        let all = s.iter().try_fold(0, |n, &b| {
            let digit = char::from(b).to_digit(16).filter(|&d| d < base)?;
            Some(n * u64::from(base) + u64::from(digit))
        });
        if let Some(n) = all {
            return Ok(n);
        }
    }
    std::str::from_utf8(s)
        .ok()
        .and_then(|v| u64::from_str_radix(v, base).ok())
        .ok_or_else(|| bad("invalid archive number"))
}
fn number<T: TryFrom<u64>>(n: u64) -> Result<T> {
    T::try_from(n).map_err(|_| bad("archive value out of range"))
}
fn pad(n: u64, a: u64) -> u64 {
    (a - n % a) % a
}
fn zeros(w: &mut impl Write, mut n: u64) -> Result<()> {
    let zero = [0; 512];
    while n != 0 {
        let k = n.min(512);
        w.write_all(&zero[..k as usize])?;
        n -= k;
    }
    Ok(())
}
fn exact(r: &mut impl Read, w: &mut impl Write, n: u64) -> Result<()> {
    if io::copy(&mut r.take(n), w)? != n {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(())
}
/// The same from what holds its bytes already, so nothing is copied on the way.
fn pour(r: &mut impl BufRead, w: &mut impl Write, mut n: u64) -> Result<()> {
    while n != 0 {
        let bytes = match r.fill_buf() {
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        if bytes.is_empty() {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let len = bytes.len().min(usize::try_from(n).unwrap_or(usize::MAX));
        w.write_all(&bytes[..len])?;
        r.consume(len);
        n -= len as u64;
    }
    Ok(())
}
/// Go past `n` bytes without a copy of them.
fn leap(r: &mut impl BufRead, n: u64) -> Result<()> {
    pour(r, &mut io::sink(), n)
}
fn skip(r: &mut impl Read, n: u64) -> Result<()> {
    exact(r, &mut io::sink(), n)
}
fn bytes(r: &mut impl Read, n: u64, max: usize) -> Result<Vec<u8>> {
    if n > max as u64 {
        return Err(bad("archive metadata too large"));
    }
    // An archive can give any size, so only what is there takes memory.
    // A name takes no growing, and a false length takes no memory.
    let mut data = Vec::with_capacity(n.min(PATH_LIMIT as u64) as usize);
    r.take(n).read_to_end(&mut data)?;
    if data.len() as u64 != n {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(data)
}

struct Input<R> {
    inner: R,
    pos: u64,
    /// Where the last cpio header starts, behind the junk that was skipped.
    header: u64,
    /// Whether a cpio header was no use, so that its member is lost.
    damaged: bool,
    /// How far the stream was looked at to tell its format, for cpio's count of blocks.
    reach: u64,
    /// What `peek` took from the stream, and how much of that has been read.
    ahead: Vec<u8>,
    used: usize,
}
impl<R> Input<R> {
    fn new(inner: R) -> Self {
        Self {
            inner,
            pos: 0,
            header: 0,
            damaged: false,
            reach: 0,
            ahead: Vec::new(),
            used: 0,
        }
    }
}
impl<R: Read> Input<BufReader<R>> {
    /// How much of what was read is still to be parsed.
    fn unread(&self) -> usize {
        self.ahead.len() - self.used + self.inner.buffer().len()
    }
}
impl<R: BufRead> Input<R> {
    /// As `peek`, for a source with a buffer that has this many bytes most of the time.
    fn look(&mut self, n: usize) -> Result<&[u8]> {
        let here = |b: &[u8]| b.len() >= n;
        if self.used == self.ahead.len() && self.inner.fill_buf().is_ok_and(here) {
            return self.inner.fill_buf();
        }
        self.peek(n)
    }
}
impl<R: Read> Input<R> {
    /// The next bytes, which stay to be read: `n` or more, or all when there are fewer.
    fn peek(&mut self, n: usize) -> Result<&[u8]> {
        while self.ahead.len() - self.used < n {
            self.ahead.drain(..self.used);
            self.used = 0;
            // The next archive can start behind these bytes.
            let mut chunk = [0; 512];
            let missing = (n - self.ahead.len()).min(chunk.len());
            match self.inner.read(&mut chunk[..missing]) {
                Ok(0) => break,
                Ok(n) => self.ahead.extend_from_slice(&chunk[..n]),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(&self.ahead[self.used..])
    }
}
impl<R: Read> Read for Input<R> {
    fn read(&mut self, b: &mut [u8]) -> Result<usize> {
        let n = if self.used < self.ahead.len() {
            let n = b.len().min(self.ahead.len() - self.used);
            b[..n].copy_from_slice(&self.ahead[self.used..][..n]);
            self.used += n;
            n
        } else {
            self.inner.read(b)?
        };
        self.pos += n as u64;
        Ok(n)
    }
}
impl<R: BufRead> BufRead for Input<R> {
    fn fill_buf(&mut self) -> Result<&[u8]> {
        if self.used < self.ahead.len() {
            return Ok(&self.ahead[self.used..]);
        }
        self.inner.fill_buf()
    }
    fn consume(&mut self, n: usize) {
        if self.used < self.ahead.len() {
            self.used += n;
        } else {
            self.inner.consume(n);
        }
        self.pos += n as u64;
    }
}
struct Output<W> {
    inner: W,
    pos: u64,
    failed: bool,
}
/// What a member's data goes into straight from its file.
trait Fill: Write {
    /// Have room for more. This writes, and `fill` only reads.
    fn ready(&mut self) -> Result<()>;
    /// Take what one read gives, `n` bytes at most.
    fn fill(&mut self, file: &mut impl Read, n: u64) -> Result<usize>;
}
impl<W: Fill> Output<W> {
    /// Add `n` bytes of a file.
    fn copy(&mut self, file: &mut impl Read, mut n: u64) -> Result<()> {
        while n != 0 {
            if let Err(err) = self.inner.ready() {
                self.failed = true;
                return Err(err);
            }
            let got = match self.inner.fill(file, n) {
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                result => result?,
            };
            self.pos += got as u64;
            n -= got as u64;
        }
        Ok(())
    }
}
/// Holds what goes into an archive until there is a whole piece of it. Each write but the
/// last ends where a piece does.
struct Pieces<W: Write> {
    inner: W,
    piece: Vec<u8>,
    /// The part of the piece that waits to be written.
    held: std::ops::Range<usize>,
    /// Whether all of it is lost, so that the data of a file need not be read.
    lost: bool,
}
impl<W: Write> Pieces<W> {
    /// The archive has `pos` bytes already.
    fn new(inner: W, size: usize, pos: u64) -> Self {
        let at = (pos % size as u64) as usize;
        Self {
            inner,
            piece: vec![0; size],
            held: at..at,
            lost: false,
        }
    }
    fn send(&mut self) -> Result<()> {
        // What could not be written is not tried again when this is dropped.
        let held = std::mem::replace(&mut self.held, 0..0);
        self.inner.write_all(&self.piece[held.clone()])?;
        let next = held.end % self.piece.len();
        self.held = next..next;
        Ok(())
    }
}
impl<W: Write> Fill for Pieces<W> {
    fn ready(&mut self) -> Result<()> {
        if self.held.end == self.piece.len() {
            self.send()?;
        }
        Ok(())
    }
    fn fill(&mut self, file: &mut impl Read, n: u64) -> Result<usize> {
        let room = &mut self.piece[self.held.end..];
        let most = usize::try_from(n).map_or(room.len(), |n| n.min(room.len()));
        let got = if self.lost { most } else { file.read(&mut room[..most])? };
        self.held.end += got;
        Ok(got)
    }
}
impl<W: Write> Write for Pieces<W> {
    fn write(&mut self, bytes: &[u8]) -> Result<usize> {
        self.ready()?;
        let room = &mut self.piece[self.held.end..];
        let len = bytes.len().min(room.len());
        room[..len].copy_from_slice(&bytes[..len]);
        self.held.end += len;
        Ok(len)
    }
    fn flush(&mut self) -> Result<()> {
        self.send()?;
        self.inner.flush()
    }
}
impl<W: Write> Drop for Pieces<W> {
    /// An archive that ends early keeps what it has so far.
    fn drop(&mut self) {
        let _ = self.send();
    }
}
#[cfg(test)]
impl Fill for Vec<u8> {
    fn ready(&mut self) -> Result<()> {
        Ok(())
    }
    fn fill(&mut self, file: &mut impl Read, n: u64) -> Result<usize> {
        file.take(n).read_to_end(self)
    }
}
#[test]
fn an_archive_is_written_in_whole_pieces() {
    struct Sizes(Vec<usize>, Vec<u8>);
    impl Write for Sizes {
        fn write(&mut self, bytes: &[u8]) -> Result<usize> {
            self.0.push(bytes.len());
            self.1.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> Result<()> {
            Ok(())
        }
    }
    let data: Vec<u8> = (0..40).collect();
    let mut sizes = Sizes(vec![], vec![]);
    let mut out = Output {
        inner: Pieces::new(&mut sizes, 8, 3),
        pos: 3,
        failed: false,
    };
    out.write_all(&data[..2]).unwrap();
    out.copy(&mut &data[2..], 20).unwrap();
    out.write_all(&data[22..23]).unwrap();
    out.flush().unwrap();
    out.write_all(&data[23..]).unwrap();
    assert_eq!(
        out.copy(&mut io::empty(), 1).unwrap_err().kind(),
        io::ErrorKind::UnexpectedEof
    );
    assert_eq!((out.pos, out.failed), (43, false));
    drop(out);
    assert_eq!(sizes.1, data);
    assert_eq!(sizes.0, [5, 8, 8, 2, 6, 8, 3]);
}
impl<W: Write> Write for Output<W> {
    fn write(&mut self, b: &[u8]) -> Result<usize> {
        let result = self.inner.write(b);
        match &result {
            Ok(0) if !b.is_empty() => self.failed = true,
            Ok(n) => self.pos += *n as u64,
            Err(err) => self.failed = err.kind() != io::ErrorKind::Interrupted,
        }
        result
    }
    fn flush(&mut self) -> Result<()> {
        self.inner.flush()
    }
}
fn run(
    is_tar: bool,
    version: &'static str,
    argv: impl Iterator<Item = std::ffi::OsString>,
) -> Result<ExitCode> {
    let mut info = bu_diag::Reports::default();
    let Some(mut opts) = Options::parse(is_tar, version, argv, &mut info)? else {
        return Ok(info.finish(
            &bu_diag::Diagnostics(if is_tar { "tar" } else { "cpio" }),
            ExitCode::SUCCESS,
        ));
    };
    #[cfg(target_os = "macos")]
    opts.metadata.prepare_reads()?;
    opts.start_display()?;
    let mut status = ExitCode::SUCCESS;
    let mut rejected = opts.list_error.take();
    let writing = matches!(opts.op, b'c' | b'r' | b'u' | b'A' | tar::DELETE);
    let result = match opts.op {
        b'c' => create::run(&opts, &mut rejected, &mut status),
        b'p' => cpio::pass::run(&opts),
        b'r' | b'u' | b'A' | tar::DELETE => tar::edit::run(&mut opts, &mut rejected, &mut status),
        _ => filter::read(&opts, |stream, file| {
            status = read_archive(&opts, stream, file)?;
            Ok(())
        }),
    };
    // The names that were listed come before what ended the list.
    let listed = opts.show_lines(true);
    let result = match result {
        Err(err) if opts.tar && !writing && err.to_string().starts_with(NO_ARCHIVE) => {
            bu_sys::eprintln!("tar: {err}");
            if !opts.files.is_empty() && opts.op != tar::TEST_LABEL {
                let _ = selection::Requests::new(&opts).finish();
            }
            Err(bad(FAILED))
        }
        // The totals are of a run that came to its end.
        Err(err) if fatal(&err) || usage(&err) => return Err(err),
        result => result,
    };
    result.and(listed).and(opts.progress.report(writing, true))?;
    if status == ExitCode::SUCCESS {
        opts.metadata.remove_sources()?;
    }
    if status == ExitCode::SUCCESS && opts.unsteady.get() {
        status = ExitCode::FAILURE;
    }
    rejected.map_or(Ok(status), Err)
}

const NO_ARCHIVE: &str = "This does not look like a tar archive";

fn usage(err: &io::Error) -> bool {
    err.get_ref().is_some_and(|e| e.is::<args::long::Usage>())
}

/// How tar ends when the archive is not whole.
const CUT: &str = "Unexpected EOF in archive\ntar: Error is not recoverable: exiting now";

fn read_archive(
    opts: &Options,
    stream: &mut dyn Read,
    file: Option<&std::fs::File>,
) -> Result<ExitCode> {
    let is_tar = opts.tar;
    let mut blocks;
    let bulk = matches!(opts.op, b't' | b'x') && opts.reads_ahead();
    // Nobody sees how much of a file is read at a time, only where its offset is left.
    let regular = |f: &&std::fs::File| !is_tar && f.metadata().is_ok_and(|m| m.is_file());
    let regular = file.filter(regular);
    let shared = regular.filter(|_| opts.archive == b"-");
    let shared = shared.and_then(|f| cpio::Shared::new(f, opts.cpio.block.unwrap_or(512)).ok());
    let whole = shared.is_some() || regular.is_some() && opts.archive != b"-";
    let (size, stream): (_, &mut dyn Read) = if bulk || whole {
        (progress::BULK, stream)
    } else if is_tar || opts.archive != b"-" {
        (opts.blocking.buffer(), stream)
    } else {
        blocks = cpio::Blocks::new(stream, opts.cpio.block.unwrap_or(512));
        (blocks.buffer(), &mut blocks)
    };
    let mut input = Input::new(io::BufReader::with_capacity(
        size,
        progress::Records {
            inner: stream,
            options: opts,
            bulk,
        },
    ));
    let res = match opts.op {
        _ if is_tar && (opts.op == b'd' || opts.verify) => tar::compare::run(opts, &mut input),
        tar::TEST_LABEL => tar::test_label(opts, &mut input),
        _ => unpack::run(opts, &mut input, file).map(|()| ExitCode::SUCCESS),
    };
    if let Some(shared) = shared {
        shared.leave(input.unread() as u64)?;
    }
    if res
        .as_ref()
        .is_err_and(|e| e.kind() == io::ErrorKind::UnexpectedEof)
    {
        if !is_tar {
            return Err(bad("premature end of file"));
        }
        if input.pos < 512 {
            return Err(bad(NO_ARCHIVE));
        }
        return Err(bad(match opts.op {
            b't' => CUT,
            b'x' if !opts.verify => {
                // The reference finds the end once in the member, and once after it.
                bu_sys::eprintln!("tar: Unexpected EOF in archive");
                CUT
            }
            _ => "Unexpected EOF in archive",
        }));
    }
    res
}

pub fn run_with_args(
    is_tar: bool,
    version: &'static str,
    argv: impl Iterator<Item = std::ffi::OsString>,
) -> ExitCode {
    let result =
        run(is_tar, version, argv).and_then(|status| Stdout::text(is_tar).flush().map(|()| status));
    let prog = if is_tar { "tar" } else { "cpio" };
    if result
        .as_ref()
        .is_err_and(|e| e.kind() == io::ErrorKind::BrokenPipe)
    {
        // The reader went away. The reference ends by SIGPIPE without a
        // message, so end the same way unless SIGPIPE was inherited ignored;
        // then say so below. SIGPIPE stays ignored while the archive is read,
        // because the decompression worker writes into a pipe whose reader
        // may stop early on a damaged archive.
        bu_sys::restore_sigpipe();
        let _ = bu_sys::process::kill(std::process::id() as i32, bu_sys::signal::SIGPIPE);
    }
    let cut = |e: &io::Error| is_tar && e.kind() == io::ErrorKind::UnexpectedEof;
    let result = result.map_err(|e| if cut(&e) { bad(CUT) } else { e });
    if let Some(text) = result.as_ref().err().and_then(reason) {
        let _ = writeln!(io::stderr(), "{prog}: {}", bu_quote::marks(&text));
        if is_tar
            && matches!(
                text.as_str(),
                "This does not look like a tar archive"
                    | "Skipping to next header"
                    | "This does not look like a tar archive\ntar: Skipping to next header"
                    | "Unexpected EOF in archive"
            )
        {
            let _ = writeln!(
                io::stderr(),
                "tar: Exiting with failure status due to previous errors"
            );
        }
    }
    result.unwrap_or_else(|err| {
        ExitCode::from(if usage(&err) { 64 } else { 2 })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn a_time_that_cpio_cannot_hold_is_the_nearest_one() {
        for (time, stored) in [(-86400, "00000000"), (7, "00000007"), (1 << 33, "FFFFFFFF")] {
            let entry = Entry {
                mtime: (time, 0),
                ..Entry::default()
            };
            let mut out = Vec::new();
            cpio::header(&mut out, Format::Newc, &entry).unwrap();
            assert_eq!(&out[46..54], stored.as_bytes());
        }
    }

    /// The reads of the buffered input, whatever the archive's sizes claim.
    #[test]
    fn damaged_archives_end_without_reading_on() {
        for (program, argv) in [
            ("tar", ["tar", "-tf", "-", "none"]),
            ("cpio", ["cpio", "-i", "-t", "none"]),
        ] {
            let suite = format!("{}/../../{program}/suite", env!("CARGO_MANIFEST_DIR"));
            for (case, bytes) in bu_case::damaged(suite).unwrap() {
                let argv = argv.iter().map(Into::into);
                let mut info = bu_diag::Reports::default();
                let options = Options::parse(program == "tar", "", argv, &mut info).unwrap();
                let mut input = bu_case::Rationed(io::Cursor::new(bytes), 16);
                let result = read_archive(&options.unwrap(), &mut input, None);
                assert!(result.is_err(), "{program} {}", case.id);
            }
        }
    }

    #[test]
    fn damaged_zip_archives_end_within_their_steps() {
        let suite = concat!(env!("CARGO_MANIFEST_DIR"), "/../../unzip/suite");
        let dir = std::env::temp_dir().join(format!("bu-archive-{}", std::process::id()));
        let file = dir.join("damaged.zip");
        std::fs::create_dir(&dir).unwrap();
        for (case, bytes) in bu_case::damaged(suite).unwrap() {
            std::fs::write(&file, bytes).unwrap();
            let into = dir.join(&case.id);
            let argv: [&OsStr; 5] = [
                "unzip".as_ref(),
                "-q".as_ref(),
                "-d".as_ref(),
                into.as_ref(),
                file.as_ref(),
            ];
            let steps = case.fuzz.unwrap().steps;
            let used = zip::steps(argv.iter().map(Into::into), steps);
            assert!(used <= steps, "{}: {used}", case.id);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
