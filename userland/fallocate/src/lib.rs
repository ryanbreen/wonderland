//! util-linux fallocate(1). Keep the allocation operation on the opened inode.
#![forbid(unsafe_code)]
use bu_opt::{Arg, Parsed, Spec};
use std::{
    cell::Cell,
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
    os::unix::fs::{FileExt, MetadataExt},
    process::ExitCode,
};

const KEEP: u32 = 1;
const PUNCH: u32 = 2;
const PUNCH_KEEP: u32 = PUNCH | KEEP;
const COLLAPSE: u32 = 8;
const ZERO: u32 = 16;
const INSERT: u32 = 32;

fn allocate(file: &File, mode: u32, start: u64, len: u64) -> io::Result<()> {
    #[cfg(target_os = "breenix")]
    use std::os::fd::AsRawFd;
    #[cfg(target_os = "breenix")]
    {
        use libbreenix::{error::Error, fs, Fd};
        fs::fallocate(
            Fd::from_raw(file.as_raw_fd() as u64),
            mode,
            start as i64,
            len as i64,
        )
        .map_err(|Error::Os(errno)| io::Error::from_raw_os_error(errno as i32))
    }
    #[cfg(target_os = "linux")]
    {
        bu_sys::fallocate(file, mode, start, len)
    }
    #[cfg(target_os = "freebsd")]
    match mode {
        0 => return bu_sys::reserve(file, start, len),
        // It keeps the size of a file that has the whole range.
        KEEP if start + len <= file.metadata()?.len() => return bu_sys::reserve(file, start, len),
        PUNCH_KEEP => return bu_sys::punch(file, start, len),
        _ => {}
    }
    #[cfg(not(any(target_os = "breenix", target_os = "linux")))]
    {
        let _ = (file, mode, start, len);
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "requires fallocate(2)",
        ))
    }
}

/// A size of at most what an offset holds.
fn size(value: Option<&OsStr>) -> Option<u64> {
    let value = bu_intarg::size(value?).ok()?;
    (value <= i64::MAX as u64).then_some(value)
}

/// Write a zero into each block that a range touches and that may have no space, as
/// posix_fallocate(3) does where the filesystem cannot reserve it. What the range holds
/// stays, if no other program writes to it meanwhile.
fn fill(file: &File, start: u64, end: u64, block: u64) -> io::Result<()> {
    let len = file.metadata()?.len();
    let mut next = start;
    while next < end {
        // The last byte of the range in this block, so that the file ends where it should.
        let at = ((next / block + 1) * block).min(end) - 1;
        let mut byte = [0];
        if at >= len || file.read_at(&mut byte, at)? == 0 || byte == [0] {
            file.write_all_at(&[0], at)?;
        }
        next = at + 1;
    }
    Ok(())
}

#[cfg(any(target_os = "breenix", target_os = "freebsd", target_os = "linux"))]
use bu_sys::seek_extent;

#[cfg(not(any(target_os = "breenix", target_os = "freebsd", target_os = "linux")))]
fn seek_extent(_: &File, _: u64, _: bool) -> io::Result<Option<u64>> {
    Err(io::ErrorKind::Unsupported.into())
}

/// Punch the zeros of a range, one filesystem block at a time. At the ends of
/// the range only its own part of a block counts, and the rest of the block
/// stays as it is.
fn dig(
    input: &mut (impl Read + Seek),
    start: u64,
    end: u64,
    block: u64,
    mut extent: impl FnMut(u64, bool) -> io::Result<Option<u64>>,
    mut punch: impl FnMut(u64, u64) -> io::Result<()>,
) -> io::Result<()> {
    if !(1..=1 << 20).contains(&block) {
        return Err(io::Error::other("unsupported filesystem block size"));
    }
    let mut pos = start;
    let mut data = vec![0; block as usize];
    while pos < end {
        let limit = match extent(pos, false) {
            Ok(None) => break,
            Ok(Some(start)) => {
                if start >= end {
                    break;
                }
                let hole = extent(start, true)?.ok_or_else(|| io::Error::other("missing hole"))?;
                if start < pos || hole <= start {
                    return Err(io::Error::other("invalid file extent"));
                }
                pos = pos.max(start / block * block);
                end.min(hole.div_ceil(block) * block)
            }
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::InvalidInput | io::ErrorKind::Unsupported
                ) =>
            {
                end
            }
            Err(e) => return Err(e),
        };
        // Both extent queries move the descriptor. Read whole blocks even
        // when a filesystem reports a boundary inside one.
        input.seek(SeekFrom::Start(pos))?;
        let mut run = pos;
        while pos < limit {
            let next = limit.min((pos / block + 1) * block);
            let data = &mut data[..(next - pos) as usize];
            input.read_exact(data)?;
            if data.iter().any(|&b| b != 0) {
                if pos > run {
                    punch(run, pos - run)?;
                }
                run = next;
            }
            pos = next;
        }
        if pos > run {
            punch(run, pos - run)?;
        }
    }
    Ok(())
}

fn run(parsed: Parsed) -> io::Result<ExitCode> {
    let bad = |s: &str| io::Error::other(s);
    let (mut offset, mut length, mut keep, mut action) = (0, None, false, None);
    let mut verbose = false;
    for o in parsed.options {
        match o.name {
            "offset" => {
                offset = size(o.value).ok_or_else(|| bad("invalid offset value specified"))?
            }
            "length" => {
                length = Some(
                    size(o.value)
                        .filter(|&n| n > 0)
                        .ok_or_else(|| bad("invalid length value specified"))?,
                )
            }
            "keep-size" => keep = true,
            "verbose" => verbose = true,
            name => {
                if action.replace(name).is_some_and(|old| old != name) {
                    return Err(bad(
                        "mutually exclusive arguments: --collapse-range --dig-holes \
                         --insert-range --punch-hole --posix --zero-range",
                    ));
                }
            }
        }
        if keep && matches!(action, Some("collapse-range" | "insert-range" | "posix")) {
            return Err(bad(
                "mutually exclusive arguments: --collapse-range --insert-range --keep-size --posix",
            ));
        }
    }
    let path = match parsed.operands.as_slice() {
        [path] => path,
        [] => return Err(bad("no filename specified")),
        _ => return Err(bad("unexpected number of arguments")),
    };
    let digging = action == Some("dig-holes");
    let mode = match action {
        Some("collapse-range") => COLLAPSE,
        Some("insert-range") => INSERT,
        Some("zero-range") => ZERO,
        Some("dig-holes" | "punch-hole") => PUNCH_KEEP,
        _ => 0,
    } | u32::from(keep);
    let end = match length {
        Some(n) => offset
            .checked_add(n)
            .filter(|&e| e <= i64::MAX as u64)
            .ok_or_else(|| bad("range exceeds file offset limit"))?,
        None if digging => i64::MAX as u64,
        None => return Err(bad("no length argument specified")),
    };
    let file = match File::options()
        // Both ways, so that a FIFO opens and then fails at once.
        .read(true)
        .write(true)
        // Only plain reservation makes a file that is missing.
        .create(mode == 0)
        .truncate(false)
        .open(path)
    {
        Ok(file) => file,
        Err(e) => {
            let mut err = bu_sys::messages().lock();
            err.write_all(b"fallocate: cannot open ")?;
            err.write_all(path.as_encoded_bytes())?;
            writeln!(err, ": {}", bu_diag::file_error(&e))?;
            return Ok(ExitCode::FAILURE);
        }
    };
    // Elsewhere the call fails where the file system cannot. FreeBSD's writes zeros then.
    #[cfg(target_os = "freebsd")]
    let holes = bu_sys::makes_holes(&file);
    #[cfg(not(target_os = "freebsd"))]
    let holes = true;
    let done = Cell::new(0);
    let apply = |at, n| {
        let mut result = allocate(&file, mode, at, n);
        let lacking = result.as_ref().is_err_and(|e| e.kind() == io::ErrorKind::Unsupported);
        if lacking && action == Some("posix") {
            let block = file.metadata()?.blksize().clamp(512, 4096);
            result = fill(&file, at, at + n, block);
        }
        result.map_err(|e| {
            let reason = match mode & KEEP {
                0 => bu_diag::file_error(&e),
                _ if lacking => "keep size mode is unsupported".into(),
                _ => bu_diag::file_error(&e),
            };
            io::Error::other(format!("fallocate failed: {reason}"))
        })
    };
    if digging {
        let meta = file.metadata()?;
        let (len, block) = (meta.len(), meta.blksize());
        dig(
            &mut &file,
            offset,
            end.min(len),
            block,
            |at, hole| seek_extent(&file, at, hole),
            |at, n| {
                if !holes {
                    return Err(bad("fallocate failed: the file system cannot make holes"));
                }
                done.set(done.get() + n);
                // Nothing follows the end of the file, so its last block goes
                // as a whole, unless the file has grown meanwhile.
                let whole = at + n == len && file.metadata()?.len() == len;
                apply(at, if whole { len.next_multiple_of(block) - at } else { n })
            },
        )
    } else {
        done.set(end - offset);
        apply(offset, end - offset)
    }?;
    if verbose {
        let mut bytes = done.get();
        // Zeros take the place of data alone, and there is none after the end of the file.
        if !holes && action == Some("punch-hole") {
            let len = file.metadata()?.len();
            bytes = end.min(len) - offset.min(len);
        }
        let what = match action {
            Some("dig-holes") => "converted to sparse holes",
            Some("punch-hole") if holes => "hole created",
            Some("punch-hole") => "zeroed",
            Some("collapse-range") => "removed",
            Some("insert-range") => "inserted",
            Some("zero-range") => "zeroed",
            _ => "allocated",
        };
        let mut out = bu_sys::stdout();
        out.write_all(path.as_encoded_bytes())?;
        writeln!(out, ": {} ({bytes} bytes) {what}.", bu_part::units::long(bytes))?;
        out.flush()?;
    }
    Ok(ExitCode::SUCCESS)
}

const HELP: &str = "Usage: fallocate [OPTIONS] -l LENGTH FILE
       fallocate -d [-o OFFSET] [-l LENGTH] FILE
Reserve space, or select one operation on a byte range.
  -l, --length N       Range size (K and KiB multiply by 1024, KB by 1000)
  -o, --offset N       Start at byte N (default 0)
  -n, --keep-size      Leave the file length unchanged
  -d, --dig-holes      Free whole blocks containing only zeros
  -p, --punch-hole     Discard data without shortening the file
  -z, --zero-range     Reserve space and clear the range
  -c, --collapse-range Remove the range and shift the tail left
  -i, --insert-range   Move the tail right to make a hole
  -x, --posix          Reserve space on any filesystem, by writing if need be
  -v, --verbose        Say what was done
  -h, --help           Show usage
  -V, --version        Show the release
";
const OPTIONS: &[Spec] = &[
    Spec::new("length", Some('l'), Arg::Required),
    Spec::new("offset", Some('o'), Arg::Required),
    Spec::new("keep-size", Some('n'), Arg::Flag),
    Spec::new("punch-hole", Some('p'), Arg::Flag),
    Spec::new("dig-holes", Some('d'), Arg::Flag),
    Spec::new("zero-range", Some('z'), Arg::Flag),
    Spec::new("collapse-range", Some('c'), Arg::Flag),
    Spec::new("insert-range", Some('i'), Arg::Flag),
    Spec::new("posix", Some('x'), Arg::Flag),
    Spec::new("verbose", Some('v'), Arg::Flag),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let diag = bu_diag::Diagnostics("fallocate");
    let args: Vec<_> = argv.skip(1).collect();
    let parsed = match bu_opt::getopt_native(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => return diag.usage_os(&e, 1),
    };
    for opt in &parsed.options {
        match opt.name {
            "help" => return diag.help(HELP, 0),
            "version" => return diag.version(env!("CARGO_PKG_VERSION"), 0),
            _ => {}
        }
    }
    match run(parsed) {
        Ok(code) => code,
        Err(e) => diag.error(e, 1),
    }
}
#[cfg(test)]
mod tests;
