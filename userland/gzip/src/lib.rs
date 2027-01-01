//! GNU gzip manual, chapters 1, 3, and 5. The four
//! entry points use gzip's diagnostic name (bcapture --linux 1.13).
#![forbid(unsafe_code)]
use bu_flate::{Format, Rest, Stats, Work};
use std::{
    collections::HashSet,
    ffi::{OsStr, OsString},
    fs::{self, File, Metadata, Permissions},
    io::{self, BufRead, BufReader, BufWriter, IsTerminal, Read, Write},
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::{MetadataExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    process::ExitCode,
};

mod filter;
mod options;
use bu_time::{Timestamp, Zone};
pub use filter::{comparison_base, compress, filter, page, quiet, report, Drain, Input};
use options::Options;
use std::time::{Duration, SystemTime};

struct Count<R> {
    inner: R,
    size: u64,
}
impl<R: Read> Read for Count<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.size += n as u64;
        Ok(n)
    }
}
impl<W: Write> Write for Count<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.size += n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}
/// The output, whose failures a message tells from those of the input.
struct Destination<W>(W);
impl<W: Write> Write for Destination<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write(buf).map_err(Unwritten::wrap)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush().map_err(Unwritten::wrap)
    }
}
#[derive(Debug)]
struct Unwritten(io::Error);
impl Unwritten {
    fn wrap(e: io::Error) -> io::Error {
        io::Error::new(e.kind(), Self(e))
    }
}
impl std::fmt::Display for Unwritten {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&bu_diag::file_error(&self.0))
    }
}
impl std::error::Error for Unwritten {}
#[derive(Default)]
struct Totals {
    files: u64,
    compressed: u64,
    plain: u64,
    overhead: u64,
}
fn ratio(size: u64, plain: u64, overhead: u64) -> String {
    // gzip 1.13 --list rounds to tenths and excludes framing.
    let saved = i128::from(plain) + i128::from(overhead) - i128::from(size);
    let tenths = if plain == 0 {
        0
    } else {
        (1000 * saved + saved.signum() * i128::from(plain / 2)) / i128::from(plain)
    };
    format!(
        "{}{}.{:01}",
        if saved < 0 && plain != 0 { "-" } else { "" },
        tenths.abs() / 10,
        tenths.abs() % 10
    )
}

fn pack<W: Write>(
    opts: &Options,
    input: &mut impl Read,
    out: &mut Count<W>,
    name: Option<&[u8]>,
    time: u32,
) -> io::Result<Conversion> {
    let mut stats = if opts.rsyncable {
        bu_flate::encode_rsyncable(input, out, opts.level, name, time)?
    } else {
        bu_flate::encode(input, out, Format::Gzip, opts.level, name, time)?
    };
    stats.header += 8; // RFC 1952 section 2.3.1, CRC32 and ISIZE.
    Ok(Conversion {
        plain: stats.size,
        compressed: out.size,
        stats,
    })
}

/// Expand a file of compress(1), and return the size of what was in it.
fn unpack_lzw(input: &mut impl BufRead, out: &mut impl Write, work: &mut Work) -> io::Result<u64> {
    let mut buf = Count {
        inner: BufWriter::new(out),
        size: 0,
    };
    bu_lzw::decode(input, &mut buf, |n| work.charge(n))?;
    buf.flush()?;
    Ok(buf.size)
}

struct Conversion {
    stats: Stats,
    compressed: u64,
    plain: u64,
}

impl Conversion {
    fn restored_time(&self, opts: &Options) -> Option<u32> {
        (opts.decode && opts.time == Some(true) && self.stats.mtime != 0)
            .then_some(self.stats.mtime)
    }
    fn restored_name(&self, opts: &Options, path: &Path) -> Option<PathBuf> {
        (opts.decode && opts.name == Some(true) && !self.stats.basename.is_empty())
            .then(|| path.with_file_name(OsStr::from_bytes(&self.stats.basename)))
    }
    fn report(&self, opts: &Options, path: Option<&Path>, dest: Option<&Path>) -> io::Result<()> {
        if !opts.verbose {
            return Ok(());
        }
        let mut err = bu_sys::stderr()?;
        if let Some(n) = self.stats.extra {
            err.write_all(b"gzip: ")?;
            err.write_all(path.map_or(b"stdin".as_slice(), |p| p.as_os_str().as_bytes()))?;
            writeln!(err, ": extra field of {n} bytes ignored")?;
        }
        if opts.list {
            return Ok(());
        }
        if opts.test {
            // For standard input the line about bytes after the end has said so.
            let said = path.is_none() && (self.stats.trailing || self.stats.padded);
            return err.write_all(if said { b"" } else { b" OK\n" });
        }
        if path.is_none() && opts.decode {
            return Ok(());
        }
        write!(
            err,
            "{:>5}%",
            ratio(self.compressed, self.plain, self.stats.header)
        )?;
        if path.is_some() {
            err.write_all(if opts.keep {
                b" -- created "
            } else {
                b" -- replaced with "
            })?;
            err.write_all(dest.map_or(b"stdout".as_slice(), |p| p.as_os_str().as_bytes()))?;
        }
        err.write_all(b"\n")
    }
}

impl Totals {
    fn line(size: u64, plain: u64, overhead: u64, name: &OsStr) -> io::Result<()> {
        let mut out = bu_sys::Stdout;
        write!(
            out,
            "{size:19} {plain:19} {:>5}% ",
            ratio(size, plain, overhead)
        )?;
        out.write_all(name.as_bytes())?;
        out.write_all(b"\n")
    }
    fn add(
        &mut self,
        opts: &Options,
        result: &Conversion,
        path: Option<&Path>,
        meta: Option<&Metadata>,
    ) -> io::Result<()> {
        let mut out = bu_sys::Stdout;
        if self.files == 0 && !opts.quiet {
            if opts.verbose {
                out.write_all(b"method  crc     date  time  ")?;
            }
            out.write_all(b"         compressed        uncompressed  ratio uncompressed_name\n")?;
        }
        let stats = &result.stats;
        if opts.verbose {
            let seconds = result
                .restored_time(opts)
                .map(i64::from)
                .unwrap_or_else(|| meta.map_or(0, MetadataExt::mtime));
            let zone =
                Zone::load(std::env::var("TZ").ok().as_deref()).unwrap_or_else(|_| Zone::utc());
            let date = Timestamp::new(seconds, 0)
                .and_then(|t| zone.format(t, "%b %e %R"))
                .map_err(|_| io::Error::other("time out of range"))?;
            if stats.lzw {
                write!(out, "compr ffffffffffffffff {date} ")?;
            } else {
                write!(out, "defla {:08x} {date} ", stats.checksum)?;
            }
        }
        self.files += 1;
        self.compressed += result.compressed;
        self.plain += stats.size;
        self.overhead = stats.header;
        let restored = result.restored_name(opts, path.unwrap_or(Path::new("")));
        let dest = restored.or_else(|| path.and_then(|p| opts.target(p)));
        let name = dest
            .as_deref()
            .or(path)
            .map_or(OsStr::new("stdout"), Path::as_os_str);
        Self::line(result.compressed, stats.size, self.overhead, name)
    }
}

struct Run {
    opts: Options,
    work: Work,
    totals: Totals,
    status: u8,
    /// A ZIP file had more files than the first, which was all that was read.
    partial: bool,
    /// Whether the name of the output is not the whole name of the input.
    shortened: bool,
    /// Say so in spite of -q.
    names_rest: bool,
    /// Damaged data or a failed output ends the work.
    broken: bool,
    /// The outputs whose inputs are gone, by device and inode.
    only: HashSet<(u64, u64)>,
}
impl Run {
    fn message(&mut self, name: &OsStr, reason: &str, status: u8, newline: bool) {
        if self.status == 0 || status == 1 {
            self.status = status
        }
        if self.opts.quiet && status != 1 && !reason.starts_with(" already exists") {
            return;
        }
        if let Ok(mut err) = bu_sys::stderr() {
            if newline {
                let _ = err.write_all(b"\n");
            }
            let _ = err.write_all(b"gzip: ");
            let _ = err.write_all(name.as_bytes());
            let _ = writeln!(err, "{reason}");
        }
    }
    /// `path` is `None` for standard input.
    fn error(&mut self, path: Option<&Path>, e: io::Error) {
        self.status = 1;
        let name = path.map_or("stdin".as_ref(), Path::as_os_str);
        match e.downcast::<Unwritten>() {
            // The output is at fault, and with -c that is no file.
            Ok(Unwritten(e)) => {
                let _ = bu_sys::stderr().and_then(|mut err| writeln!(err));
                let path = path.filter(|_| !self.opts.stdout);
                let target = path.and_then(|path| self.opts.target(path));
                self.broken = true;
                Self::report_error(
                    target.as_deref().map_or("stdout".as_ref(), Path::as_os_str),
                    e,
                )
            }
            Err(e) => Self::report_error(name, e),
        }
    }
    fn report_error(name: &OsStr, e: io::Error) {
        if let Ok(mut err) = bu_sys::stderr() {
            let _ = Self::write_error(&mut err, name, e);
        }
    }
    fn write_error(mut out: impl Write, name: &OsStr, e: io::Error) -> io::Result<()> {
        let reason = if e.kind() == io::ErrorKind::UnexpectedEof {
            "unexpected end of file".to_string()
        } else {
            bu_diag::file_error(&e)
        };
        // Refusals, of a format or a terminal, have no line before them, nor does a bad header.
        let unsupported = reason.ends_with(" -- not supported");
        let refused = unsupported || reason.starts_with("header checksum ");
        if name == "stdin" && e.kind() != io::ErrorKind::Other && !refused
            || matches!(
                e.kind(),
                io::ErrorKind::UnexpectedEof | io::ErrorKind::InvalidData
            ) && !refused
        {
            writeln!(out)?;
        }
        out.write_all(b"gzip: ")?;
        out.write_all(name.as_bytes())?;
        let predicate = unsupported && !reason.starts_with("unknown method");
        let colon = if predicate || e.kind() == io::ErrorKind::Unsupported {
            ""
        } else {
            ":"
        };
        writeln!(out, "{colon} {reason}")
    }

    /// An error in the data. After a wrong sum, a test or a list goes on.
    fn damaged(&mut self, e: io::Error) -> io::Error {
        let (kind, text) = (e.kind(), e.to_string());
        let looks = self.opts.test || self.opts.list;
        let sum = text.ends_with("crc error") || text.ends_with("length error");
        let refused = text.ends_with(" -- not supported") || text.starts_with("header checksum ");
        self.broken = match kind {
            io::ErrorKind::UnexpectedEof => true,
            io::ErrorKind::InvalidData => !(refused || looks && sum),
            _ => false,
        };
        if text == "corrupt input." && !(looks || self.opts.stdout) {
            return io::Error::new(kind, "corrupt input. Use zcat to recover some data.");
        }
        e
    }

    fn convert(
        &mut self,
        mut input: impl Read,
        output: &mut impl Write,
        path: Option<&Path>,
        meta: Option<&Metadata>,
    ) -> io::Result<Conversion> {
        let out = &mut Count {
            inner: Destination(output),
            size: 0,
        };
        let shown = path.filter(|_| self.opts.verbose && !self.opts.list);
        let name = || {
            if let (Some(p), Ok(mut err)) = (shown, bu_sys::stderr()) {
                let _ = err.write_all(&[p.as_os_str().as_bytes(), b":\t"].concat());
            }
        };
        if !self.opts.decode {
            name();
            let name = path
                .and_then(Path::file_name)
                .filter(|_| self.opts.name != Some(false) || self.shortened)
                .map(OsStrExt::as_bytes);
            let time = meta
                .filter(|_| self.opts.time != Some(false))
                .map(|m| u32::try_from(m.mtime()).unwrap_or(0));
            // RFC 1952 section 2.3.1. Zero means that there is no time.
            if time == Some(0) {
                self.message(
                    path.map_or(OsStr::new("stdin"), Path::as_os_str),
                    ": warning: file timestamp out of range for gzip format",
                    2,
                    false,
                );
            }
            let time = time.unwrap_or(0);
            return pack(&self.opts, &mut input, out, name, time);
        }
        self.work.charge(1)?;
        // A small file needs little room: one read for its bytes, and one for its end.
        let size = meta.filter(|m| m.is_file() && m.len() > 0);
        let size = size.map_or(65535, |m| m.len().min(65535)) as usize;
        let counted = Count {
            inner: input,
            size: 0,
        };
        let mut counted = BufReader::with_capacity((size + 1).next_multiple_of(4096), counted);
        let mut magic = [0; 2];
        let force_copy = self.opts.force && (self.opts.stdout || path.is_none()) && !self.opts.list;
        if let Err(e) = counted.read_exact(&mut magic) {
            if !force_copy || e.kind() != io::ErrorKind::UnexpectedEof {
                return Err(self.damaged(e));
            }
            let size = counted.get_ref().size;
            out.write_all(&magic[..size as usize])?;
            return Ok(Conversion {
                stats: Stats::default(),
                plain: out.size,
                compressed: size,
            });
        }
        let mut head = magic.to_vec();
        if magic == [31, 139] {
            counted.by_ref().take(1).read_to_end(&mut head)?;
        }
        // A refusal of the format does not follow the name.
        if match magic {
            [31, 139] => head.get(2) == Some(&8),
            [31, 157] | [b'P', b'K'] => true,
            _ => force_copy,
        } {
            name();
        }
        let mut reader = head.as_slice().chain(&mut counted);
        let stats = match magic {
            [31, 139] => {
                let info = if force_copy {
                    bu_flate::decode_and_copy(&mut reader, &mut *out, &mut self.work)
                } else {
                    bu_flate::decode(&mut reader, &mut *out, Format::Gzip, &mut self.work)
                };
                let mut info = info.map_err(|e| self.damaged(e))?;
                let alone = info.members == 1 && !info.trailing && !info.padded;
                info.header = if alone && info.header > 0 {
                    info.header + 8
                } else {
                    0
                }; // RFC 1952 CRC32 and ISIZE
                if info.lzw {
                    let size = unpack_lzw(&mut [31].chain(&mut reader), out, &mut self.work)
                        .map_err(|e| self.damaged(e))?;
                    info = Stats {
                        size,
                        header: 0,
                        trailing: false,
                        ..info
                    };
                }
                info
            }
            // ArchiveTeam "Compress (Unix)", 0x1f compression family,
            // and Library of Congress FDD000531 (LZW and SCO LZH).
            [31, 157] => Stats {
                size: unpack_lzw(&mut reader, out, &mut self.work).map_err(|e| self.damaged(e))?,
                members: 1,
                lzw: true,
                ..Stats::default()
            },
            [31, 30 | 31] => return Err(io::Error::other("pack format is unsupported")),
            [31, 160] => return Err(io::Error::other("SCO compress -H format is unsupported")),
            [b'P', b'K'] => {
                // Only the end of the first entry tells whether there are more, so a
                // search reads on after grep has seen enough.
                let result = if self.names_rest {
                    bu_flate::unzip(&mut reader, &mut Drain::new(&mut *out), &mut self.work)
                } else {
                    bu_flate::unzip(&mut reader, out, &mut self.work)
                };
                let (stats, rest) = result.map_err(|e| self.damaged(e))?;
                // A file on disk has to stand for all of the archive.
                if rest != Rest::Nothing && !self.opts.stdout && path.is_some() {
                    let reason = match rest {
                        Rest::Entries => "has more than one entry -- unchanged",
                        _ => "has unknown data after its first entry -- unchanged",
                    };
                    return Err(io::Error::new(io::ErrorKind::Unsupported, reason));
                }
                if rest == Rest::Entries {
                    self.partial = true;
                    let quiet = self.opts.quiet && !self.names_rest;
                    let quiet = std::mem::replace(&mut self.opts.quiet, quiet);
                    self.message(
                        path.map_or(OsStr::new("stdin"), Path::as_os_str),
                        " has more than one entry--rest ignored",
                        2,
                        false,
                    );
                    self.opts.quiet = quiet;
                }
                stats
            }
            _ if force_copy => {
                io::copy(&mut reader, &mut *out)?;
                Stats::default()
            }
            _ => {
                // Standard input is not read beyond this, nor is a file after it.
                self.broken = path.is_none();
                self.totals.overhead = 0;
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "not in gzip format",
                ));
            }
        };
        if stats.trailing || stats.padded && self.opts.verbose {
            let what = if stats.trailing {
                "garbage"
            } else {
                "zero bytes"
            };
            self.message(
                path.map_or(OsStr::new("stdin"), Path::as_os_str),
                &format!(": decompression OK, trailing {what} ignored"),
                2,
                true,
            );
        }
        Ok(Conversion {
            stats,
            plain: out.size,
            compressed: counted.get_ref().size,
        })
    }

    fn filter(
        &mut self,
        input: impl Read,
        path: Option<&Path>,
        meta: Option<&Metadata>,
    ) -> io::Result<()> {
        let result = if self.opts.test || self.opts.list {
            self.convert(input, &mut io::sink(), path, meta)?
        } else {
            // The option -c with a file is a request that needs no second one.
            let asked = self.opts.stdout && path.is_some_and(|p| p != Path::new("-"));
            let compresses = !self.opts.decode;
            if compresses && !self.opts.force && !asked && io::stdout().is_terminal() {
                return Err(io::Error::other(
                    "compressed data not written to a terminal",
                ));
            }
            self.convert(input, &mut bu_sys::Stdout, path, meta)?
        };
        // As in gzip 1.13, bytes after the end leave a file out of the list.
        if self.opts.list && !(result.stats.trailing || result.stats.padded) {
            self.totals.add(&self.opts, &result, path, meta)?;
        }
        result.report(&self.opts, path, None)
    }

    fn file(&mut self, path: &Path, entry_meta: &Metadata) -> io::Result<()> {
        let name = path.as_os_str();
        if entry_meta.is_dir() {
            if !self.opts.recursive {
                self.message(name, " is a directory -- ignored", 2, false);
                return Ok(());
            }
            // Snapshot entries before creating their siblings.
            let entries = fs::read_dir(path)?.collect::<io::Result<Vec<_>>>()?;
            for entry in entries {
                let child = entry.path();
                if (self.opts.force || self.opts.stdout)
                    && entry.file_type()?.is_symlink()
                    && child.is_dir()
                {
                    continue;
                }
                self.operand(&child);
            }
            return Ok(());
        }
        // Follow forced file links for data and attributes. Skip directory
        // links to avoid cycles, and keep the entry identity for unlink.
        // Opening any other link is an error, as with O_NOFOLLOW.
        if entry_meta.is_symlink() && !self.opts.force && !self.opts.stdout {
            return Err(io::Error::from_raw_os_error(bu_sys::errno::ELOOP));
        }
        let target;
        let meta = if self.opts.force && entry_meta.is_symlink() {
            target = fs::metadata(path)?;
            if target.is_dir() {
                return Ok(());
            }
            &target
        } else {
            entry_meta
        };
        if !meta.is_file() && !self.opts.stdout {
            self.message(
                name,
                " is not a directory or a regular file - ignored",
                2,
                false,
            );
            return Ok(());
        }
        // What cannot be read is an error, whatever its name.
        let input = if meta.is_file() {
            Some(File::open(path)?)
        } else {
            None
        };
        // Below a folder, only a suffix makes a file one to list or test.
        let reads = self.opts.list || self.opts.test;
        if self.opts.recursive && reads && self.opts.suffix(path).is_none() {
            if self.opts.verbose {
                self.message(name, ": unknown suffix -- ignored", 2, false);
            }
            return Ok(());
        }
        if self.opts.stdout {
            let input = input.map_or_else(|| File::open(path), Ok)?;
            return self.filter(input, Some(path), Some(meta));
        }
        for (bit, reason) in [
            (0o4000, " is set-user-ID on execution - ignored"),
            (0o2000, " is set-group-ID on execution - ignored"),
            (0o1000, " has the sticky bit set - file ignored"),
        ] {
            if meta.mode() & bit != 0 {
                self.message(name, reason, 2, false);
                return Ok(());
            }
        }
        if meta.nlink() > 1 && !self.opts.force {
            let others = meta.nlink() - 1;
            let links = if others == 1 { "link" } else { "links" };
            let reason = format!(" has {others} other {links} -- file ignored");
            self.message(name, &reason, 2, false);
            return Ok(());
        }
        // Nothing to do for a file is no news below a folder.
        let suffixes = self.opts.verbose || !self.opts.recursive && !self.opts.quiet;
        if !self.opts.decode && !self.opts.force {
            if let Some(s) = self.opts.suffix(path) {
                if suffixes {
                    let mut message = name.to_owned();
                    message.push(" already has ");
                    message.push(OsStr::from_bytes(s));
                    self.message(&message, " suffix -- unchanged", 0, false);
                }
                return Ok(());
            }
        }
        let Some(mut dest) = self.opts.target(path) else {
            if suffixes {
                self.message(name, ": unknown suffix -- ignored", 2, false);
            }
            return Ok(());
        };
        let input = input.map_or_else(|| File::open(path), Ok)?;
        if !same(&input.metadata()?, meta) {
            return Err(io::Error::other("input changed"));
        }
        let long = |e: io::Error| e.kind() == io::ErrorKind::InvalidFilename;
        self.shortened = !self.opts.decode && fs::symlink_metadata(&dest).is_err_and(long);
        if self.shortened {
            dest = self.opts.shortened(path).unwrap_or(dest);
            // A result of this run stays, and the message about that comes later.
            let free = match fs::symlink_metadata(&dest) {
                Ok(old) => self.opts.force && !self.only.contains(&id(&old)),
                Err(_) => true,
            };
            if !self.opts.verbose && free {
                let mut message = name.to_owned();
                message.push(" compressed to ");
                message.push(&dest);
                self.message(&message, "", 0, false);
            }
        }
        // With -N the final basename is unknown until decoding. With -f
        // an existing output must survive corrupt data or a failed write.
        // Stage either operation in a sibling opened with create_new.
        let renames = self.opts.decode && self.opts.name == Some(true);
        let mut replace = self.opts.force;
        if !replace && !renames && fs::symlink_metadata(&dest).is_ok() {
            if !self.may_replace(&dest) {
                return Ok(());
            }
            replace = true;
        }
        let staged = replace || renames;
        let output = if staged {
            path.with_file_name(format!(".gzip-{}.tmp", std::process::id()))
        } else {
            dest.clone()
        };
        let (guard, mut out) = match bu_sys::ScratchFile::create(output) {
            Ok(pair) => pair,
            Err(e) if !staged && e.kind() == io::ErrorKind::AlreadyExists => {
                self.exists(&dest);
                return Ok(());
            }
            Err(e) => return Err(Unwritten::wrap(e)),
        };
        let output = guard.path();
        let created = out.metadata()?;
        let result = (|| {
            let conversion = self.convert(input, &mut out, Some(path), Some(meta))?;
            if let Some(restored) = conversion.restored_name(&self.opts, path) {
                dest = restored;
            }
            out.flush()?;
            if created.uid() != meta.uid() || created.gid() != meta.gid() {
                // An unprivileged caller may be unable to restore the input's group.
                // It cannot give a file away either, but it can choose among its groups.
                let own = std::os::unix::fs::fchown::<&File>;
                if own(&out, Some(meta.uid()), Some(meta.gid())).is_err() {
                    let _ = own(&out, None, Some(meta.gid()));
                }
            }
            out.set_permissions(Permissions::from_mode(meta.mode() & 0o777))?;
            let modified = match conversion.restored_time(&self.opts) {
                Some(t) => SystemTime::UNIX_EPOCH + Duration::from_secs(u64::from(t)),
                None => meta.modified()?,
            };
            out.set_times(
                fs::FileTimes::new()
                    .set_accessed(meta.accessed()?)
                    .set_modified(modified),
            )?;
            if self.opts.synchronous {
                out.sync_all()?;
            }
            if !same(&created, &fs::symlink_metadata(output)?) {
                return Err(io::Error::other("output changed"));
            }
            if staged {
                if fs::symlink_metadata(&dest)
                    .is_ok_and(|m| same(meta, &m) || same(entry_meta, &m) || same(&created, &m))
                {
                    return Err(io::Error::other("input and output are the same file"));
                }
                if !replace {
                    // Link publishes without clobbering even a dangling symlink.
                    match fs::hard_link(output, &dest) {
                        Ok(()) => fs::remove_file(output)?,
                        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                            if !self.may_replace(&dest) {
                                return Ok(None);
                            }
                            replace = true;
                        }
                        Err(e) => return Err(e),
                    }
                }
                if replace {
                    // gzip 1.13 loses the earlier file here.
                    let old = fs::symlink_metadata(&dest);
                    if self.opts.force && old.is_ok_and(|m| self.only.contains(&id(&m))) {
                        let name = dest.as_os_str();
                        let reason = " already exists, made from an earlier file;\tnot overwritten";
                        self.message(name, reason, 2, self.opts.verbose);
                        return Ok(None);
                    }
                    fs::rename(output, &dest)?;
                }
            }
            Ok(Some(conversion))
        })();
        let conversion = match result {
            Ok(Some(c)) => c,
            Ok(None) => return Ok(()),
            Err(e) => return Err(e),
        };
        guard.keep()?;
        if !same(&created, &fs::symlink_metadata(&dest)?) {
            return Err(io::Error::other("output changed"));
        }
        if self.opts.synchronous {
            let parent = dest
                .parent()
                .filter(|dir| !dir.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            File::open(parent)?.sync_all()?;
        }
        if !self.opts.keep {
            if !same(entry_meta, &fs::symlink_metadata(path)?) {
                return Err(io::Error::other("input changed"));
            }
            fs::remove_file(path)?;
            self.only.insert(id(&created));
        }
        conversion.report(&self.opts, Some(path), Some(&dest))
    }
    /// Ask at a terminal whether to replace a file, and say so if it stays.
    fn may_replace(&mut self, path: &Path) -> bool {
        let input = io::stdin();
        if !input.is_terminal() {
            self.exists(path);
            return false;
        }
        let ask = |text: &[u8]| bu_sys::stderr().and_then(|mut err| err.write_all(text));
        let name = path.as_os_str().as_bytes();
        let end = b" already exists; do you wish to overwrite (y or n)? ";
        let _ = ask(&[b"gzip: ", name, end].concat());
        let mut line = Vec::new();
        let read = input.lock().read_until(b'\n', &mut line);
        if read.is_ok() && matches!(line.first(), Some(b'y' | b'Y')) {
            return true;
        }
        let _ = ask(b"\tnot overwritten\n");
        if self.status == 0 {
            self.status = 2;
        }
        false
    }
    fn exists(&mut self, path: &Path) {
        self.message(
            path.as_os_str(),
            " already exists;\tnot overwritten",
            2,
            false,
        )
    }
    fn resolve(&self, path: &Path) -> (PathBuf, io::Result<Metadata>) {
        let mut path = path.to_owned();
        let mut meta = fs::symlink_metadata(&path);
        // Where a link is followed, one that leads nowhere is not there.
        if self.opts.decode && (self.opts.stdout || self.opts.force) {
            if let Err(e) = fs::metadata(&path) {
                meta = Err(e);
            }
        }
        if self.opts.decode
            && self.opts.suffix(&path).is_none()
            && meta
                .as_ref()
                .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
        {
            for ext in [
                self.opts.suffix.as_os_str(),
                OsStr::new(".gz"),
                OsStr::new(".z"),
                OsStr::new("-z"),
                OsStr::new(".Z"),
            ] {
                let mut candidate = path.clone();
                candidate.as_mut_os_string().push(ext);
                meta = fs::symlink_metadata(&candidate);
                if meta.is_ok() {
                    path = candidate;
                    break;
                }
            }
            if meta.is_err() {
                path.as_mut_os_string().push(&self.opts.suffix);
            }
        }
        (path, meta)
    }
    fn operand(&mut self, path: &Path) {
        if self.broken {
            return;
        }
        let (path, meta) = self.resolve(path);
        if let Err(e) = meta.and_then(|m| self.file(&path, &m)) {
            self.error(Some(&path), e)
        }
    }
}

fn id(m: &Metadata) -> (u64, u64) {
    (m.dev(), m.ino())
}
fn same(a: &Metadata, b: &Metadata) -> bool {
    id(a) == id(b)
}

pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    run_with_args("gzip", env!("CARGO_PKG_VERSION"), argv)
}

pub fn run_with_args(
    command: &str,
    version: &'static str,
    argv: impl Iterator<Item = OsString>,
) -> ExitCode {
    if let Err(e) = bu_sys::default_sigpipe() {
        return bu_diag::Diagnostics("gzip").error(e, 1);
    }
    let (opts, files) = match Options::parse(command, version, argv) {
        Ok(parsed) => parsed,
        Err(code) => return code,
    };
    let mut state = Run {
        opts,
        work: Work::default(),
        totals: Totals::default(),
        status: 0,
        partial: false,
        shortened: false,
        names_rest: false,
        broken: false,
        only: HashSet::new(),
    };
    let several = files.len() > 1;
    for file in files {
        if state.broken {
            break;
        }
        if file == "-" {
            let input = bu_sys::stdin().and_then(|stdin| {
                if state.opts.decode && !state.opts.force && stdin.is_terminal() {
                    return Err(io::Error::other("compressed data not read from a terminal"));
                }
                let meta = bu_sys::stdin_file().and_then(|file| file.metadata());
                let meta = meta.ok().filter(Metadata::is_file);
                state.filter(stdin, None, meta.as_ref())
            });
            if let Err(e) = input {
                state.error(None, e)
            }
        } else {
            state.operand(Path::new(&file))
        }
    }
    let t = &state.totals;
    if several && t.plain > 0 && !state.opts.quiet && !state.broken {
        if state.opts.verbose {
            let _ = bu_sys::Stdout.write_all(b"                            ");
        }
        if let Err(e) = Totals::line(t.compressed, t.plain, t.overhead, OsStr::new("(totals)")) {
            state.status = 1;
            Run::report_error("stdout".as_ref(), e)
        }
    }
    ExitCode::from(state.status)
}
