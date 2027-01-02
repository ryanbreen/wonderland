#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_nls::Numbers;
use bu_opt::{Arg, Spec};
use std::ffi::OsString;
use std::process::ExitCode;
const HELP: &str = "Usage: tail [OPTION]... [FILE]...
  -NUM or +NUM alone counts from the end or start. Append b, c, or l, then optional f.
  -n --lines=N  Count records   -c --bytes=N  Count bytes
  -q --quiet --silent  Hide headings   -v --verbose  Always show headings
  -z --zero-terminated  Separate records with NUL
Print the last ten lines by default. +N starts at position N.
  -f --follow[=descriptor|name]  Watch an open file or its path
  -F  Follow by name with --retry   --retry  Keep watching unavailable files
  --pid=PID  Stop when the writer exits
  -s --sleep-interval=SECONDS  Set the polling interval
  --max-unchanged-stats=N  Recheck a quiet path after N polls
  --help  Show usage
  --version  Show the release
";
const OPTIONS: &[Spec] = &[
    Spec::new("bytes", Some('c'), Arg::Required),
    Spec::new("lines", Some('n'), Arg::Required),
    Spec::new("quiet", Some('q'), Arg::Flag),
    Spec::new("silent", None, Arg::Flag),
    Spec::new("verbose", Some('v'), Arg::Flag),
    Spec::new("zero-terminated", Some('z'), Arg::Flag),
    Spec::new("follow", None, Arg::Optional),
    Spec::new("", Some('f'), Arg::Flag),
    Spec::short_only("rotation", 'F'),
    Spec::new("retry", None, Arg::Flag),
    Spec::new("pid", None, Arg::Required),
    Spec::new("sleep-interval", Some('s'), Arg::Required),
    Spec::new("max-unchanged-stats", None, Arg::Required),
    // Ways to read and to follow that the original's own tests ask for. The output
    // is the same.
    Spec::new("-disable-inotify", None, Arg::Flag),
    Spec::new("-presume-input-pipe", None, Arg::Flag),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
    Spec::short_only("0", '0'),
    Spec::short_only("1", '1'),
    Spec::short_only("2", '2'),
    Spec::short_only("3", '3'),
    Spec::short_only("4", '4'),
    Spec::short_only("5", '5'),
    Spec::short_only("6", '6'),
    Spec::short_only("7", '7'),
    Spec::short_only("8", '8'),
    Spec::short_only("9", '9'),
];
// The 2001 standard reserves +NUM for a filename. Before 2001 even
// "-c file" selected the default byte count rather than consuming file.
fn traditional(word: &str, version: i64) -> Option<String> {
    let body = word.strip_prefix(['-', '+'])?;
    let plus = word.starts_with('+');
    if plus && version == 200112 {
        return None;
    }
    let (digits, flags) = body.split_at(body.bytes().take_while(u8::is_ascii_digit).count());
    let unit = flags.strip_suffix('f').unwrap_or(flags);
    if !matches!(unit, "" | "b" | "c" | "l") {
        return None;
    }
    if digits.is_empty() && !plus && version != 199209 && matches!(body, "" | "c" | "f") {
        return None;
    }
    let count = if digits.is_empty() { "10" } else { digits };
    let sign = if plus { "+" } else { "" };
    let follow = if flags.ends_with('f') { "f" } else { "" };
    let (opt, scale) = match unit {
        "b" => ("c", "b"),
        "c" => ("c", ""),
        _ => ("n", ""),
    };
    Some(format!("-{follow}{opt}{sign}{count}{scale}"))
}

/// The text of an option's value, as an error shows it.
fn text(value: Option<&OsStr>) -> String {
    let value = value.unwrap_or_default();
    value
        .to_str()
        .map(str::to_owned)
        .unwrap_or_else(|| bu_quote::diagnostic(value).into())
}
/// A number that may be larger than any count: that is as good as the largest one.
fn all_digits(text: &str) -> Option<u64> {
    let digits = !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    digits.then(|| text.parse().unwrap_or(u64::MAX))
}
/// A count with an optional size suffix.
fn number(text: &str) -> Option<usize> {
    let (digits, suffix) = text.split_at(text.bytes().take_while(u8::is_ascii_digit).count());
    let count = match digits {
        "" => 1,
        _ => all_digits(digits)?,
    };
    if suffix.is_empty() {
        return (!digits.is_empty()).then_some(count as usize);
    }
    let bu_fmt::BlockSize::Fixed(unit, _) = bu_fmt::BlockSize::parse(&format!("1{suffix}"))? else {
        return None;
    };
    let total = u128::from(count).saturating_mul(unit.get());
    Some(total.try_into().unwrap_or(usize::MAX))
}

pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    let name = "tail";
    let diag = Diagnostics(name);
    if let Err(e) = bu_sys::default_sigpipe() {
        return diag.error(e, 1);
    }
    let mut args: Vec<_> = argv.skip(1).collect();
    let version = bu_sys::configuration::posix2_version();
    // The old form takes one file, and no other option.
    let file = |word: &OsString| word == "-" || !word.as_encoded_bytes().starts_with(b"-");
    if match args.as_slice() {
        [_] => true,
        [_, word] => file(word) || word == "--",
        [_, sep, _] => sep == "--",
        _ => false,
    } {
        let word = &mut args[0];
        if let Some(option) = word.to_str().and_then(|s| traditional(s, version)) {
            *word = option.into();
        }
    }
    let (parsed, read) = bu_opt::getopt_partial(OPTIONS, &args);
    for opt in &parsed.options {
        match opt.name {
            "help" => return diag.report_help(HELP, 0),
            "version" => return diag.report_version(env!("CARGO_PKG_VERSION"), 0),
            digit if digit.parse::<u8>().is_ok() => break,
            _ => {}
        }
    }
    let files = parsed.operands;

    let mut files = files;
    if files.is_empty() {
        files.push(OsStr::new("-"))
    }
    let mut headers = files.len() > 1;
    let mut bytes = false;
    let mut delimiter = b'\n';
    let mut count = 10;
    let mut special = false;

    let mut follow = false;
    let mut polls = false;
    let mut by_name = false;
    let mut retry = false;
    let mut pids = Vec::new();
    let mut interval = 1_000_000_000;
    let mut limit = 5;

    for o in parsed.options {
        match o.name {
            "quiet" | "silent" => headers = false,
            "verbose" => headers = true,
            "zero-terminated" => delimiter = 0,
            "bytes" | "lines" => {
                bytes = o.name == "bytes";
                let value = text(o.value);
                // Once a count is from the start, later ones are too.
                let plus = value.starts_with('+');
                special |= plus;
                let unsigned = value.strip_prefix('-').unwrap_or(&value);
                let digits = unsigned.strip_prefix('+').unwrap_or(unsigned).trim_start();
                count = match number(digits) {
                    Some(n) if plus || !unsigned.starts_with('+') => n,
                    _ => {
                        let unit = if bytes { "bytes" } else { "lines" };
                        return diag.error(
                            format!("invalid number of {unit}: {}", bu_quote::locale(unsigned)),
                            1,
                        );
                    }
                };
            }

            "follow" | "" | "rotation" => {
                follow = true;
                by_name = match o.name {
                    "rotation" => {
                        retry = true;
                        true
                    }
                    _ => match o.value {
                        None => false,
                        Some(how) => {
                            match bu_choice::choose("--follow", how, &[&["descriptor"], &["name"]])
                            {
                                Ok(how) => how == "name",
                                Err(e) => return diag.usage(e, 1),
                            }
                        }
                    },
                }
            }
            "retry" => retry = true,
            "pid" => match text(o.value).parse::<i64>() {
                Ok(n) if n >= 0 => match i32::try_from(n) {
                    Ok(n) => pids.push(n),
                    Err(_) => {
                        return diag.error(
                            format!("invalid PID: ‘{n}’: Value too large for defined data type"),
                            1,
                        );
                    }
                },
                _ => {
                    return diag.error(
                        format!("invalid PID: {}", bu_quote::locale(text(o.value))),
                        1,
                    )
                }
            },
            "sleep-interval" => match Numbers::current().plain(&text(o.value)).parse::<f64>() {
                Ok(n) if n >= 0. => interval = ((n * 1e9) as u64).max(1_000_000),
                _ => {
                    return diag.error(
                        format!(
                            "invalid number of seconds: {}",
                            bu_quote::locale(text(o.value))
                        ),
                        1,
                    );
                }
            },
            "max-unchanged-stats" => match all_digits(&text(o.value)) {
                Some(n) => limit = n,
                None => {
                    return diag.error(
                        format!(
                            "invalid maximum number of unchanged stats between opens: {}",
                            bu_quote::locale(text(o.value))
                        ),
                        1,
                    );
                }
            },
            "-disable-inotify" => polls = true,
            "-presume-input-pipe" => {}
            // -NUM is an option only on its own or with one file.
            digit => {
                let text = format!("option used in invalid context -- {digit}");
                return diag.error(text, 1);
            }
        }
    }
    // The options before one that is wrong come first.
    if let Err(e) = read {
        return diag.usage(e.to_string_lossy(), 1);
    }
    if retry && !follow {
        diag.error(
            "warning: --retry ignored; --retry is useful only when following",
            0,
        );
    } else if retry && !by_name {
        diag.error("warning: --retry only effective for the initial open", 0);
    }
    if !pids.is_empty() && !follow {
        diag.error(
            "warning: PID ignored; --pid=PID is useful only when following",
            0,
        );
    }
    pids.retain(|&pid| pid != 0);
    if count == 0 && !special && !follow {
        return ExitCode::SUCCESS;
    }
    // From the start, the first line or byte has the number 1.
    let skip = if special { count.saturating_sub(1) } else { 0 };
    // Where only bytes count, a file that cannot be read ends the run, but for one that is
    // smaller than a block and that is read for its last bytes.
    let whole = |small: bool| match special {
        true => bytes || skip == 0,
        false => bytes && !small,
    };
    let mut failed = false;
    let result = bu_diag::stdout(|out| {
        let mut watches = Vec::new();
        let mut last = None;
        let mut buf = vec![0; bu_io::PIECE];
        for (index, path) in files.into_iter().enumerate() {
            let stdin = path == "-";
            if stdin && by_name {
                return Err(io::Error::other("cannot follow '-' by name"));
            }
            let mut file = if stdin {
                let own = bu_sys::stdin_file().and_then(|f| Ok((f.metadata()?.is_file(), f)));
                match own {
                    Ok((regular, f)) => regular.then_some(f),
                    Err(e) => {
                        if headers {
                            header(out, path, last.is_some())?;
                            last = Some(index)
                        }
                        out.flush()?;
                        let reason = bu_diag::file_error(&e);
                        diag.error(format!("cannot fstat {}: {reason}", label(path)), 1);
                        failed = true;
                        continue;
                    }
                }
            } else {
                match File::open(path) {
                    Ok(f) => Some(f),
                    Err(e) => {
                        if follow {
                            out.flush()?;
                        }
                        diag.error(
                            format!(
                                "cannot open {} for reading: {}",
                                bu_quote::diagnostic(path),
                                bu_diag::file_error(&e)
                            ),
                            1,
                        );
                        failed = true;
                        if follow && retry {
                            watches.push(Watch {
                                path,
                                file: None,
                                unfit: false,
                                index,
                                unchanged: 0,
                            })
                        }
                        continue;
                    }
                }
            };
            if headers {
                header(out, path, last.is_some())?;
                last = Some(index)
            }
            // What is before the place where the output starts is passed over in a file.
            let mut placed = false;
            let mut small = false;
            // A file is read up to the end that it has now, so that one to which the output
            // goes does not grow without end. What is added later is for -f.
            let mut limit = u64::MAX;
            if let Some(f) = file.as_mut() {
                let meta = f.metadata()?;
                small = meta.len() < meta.blksize();
                if meta.is_file() && meta.len() != 0 {
                    placed = if special {
                        bytes && seek_bytes(f, meta.len(), skip)?
                    } else {
                        seek_suffix(f, meta.len(), count, bytes, delimiter)?
                    };
                    limit = meta.len().saturating_sub(f.stream_position()?);
                }
            }
            let input: &mut dyn Read = match &mut file {
                Some(f) => f,
                None => &mut io::stdin().lock(),
            };
            let input = &mut input.take(limit);
            let unit = if bytes {
                Unit::Byte
            } else {
                Unit::End(delimiter)
            };
            let done = if special || placed {
                copy_from(input, if placed { 0 } else { skip }, unit, &mut buf, out)
            } else {
                copy_last(input, count, unit, out)
            };
            if let Err(e) = done {
                let e = match e {
                    Fault::Read(e) => e,
                    Fault::Write(e) => return Err(e),
                };
                let text = format!("error reading {}: {}", label(path), bu_diag::file_error(&e));
                if whole(small) {
                    return Err(io::Error::other(text));
                }
                out.flush()?;
                diag.error(text, 1);
                if follow && e.kind() == io::ErrorKind::IsADirectory {
                    let name = bu_diag::input_name(path);
                    let end = if retry { "" } else { GIVING_UP };
                    let why = "cannot follow end of this type of file";
                    diag.error(format!("{name}: {why}{end}"), 1);
                    if retry && by_name {
                        watches.push(Watch {
                            path,
                            file: None,
                            unfit: true,
                            index,
                            unchanged: 0,
                        })
                    }
                }
                failed = true;
                continue;
            }
            if follow && file.is_some() {
                watches.push(Watch {
                    path,
                    file,
                    unfit: false,
                    index,
                    unchanged: 0,
                })
            }
        }
        out.flush()?;
        if follow && failed && watches.is_empty() {
            diag.error("no files remaining", 1);
        }
        let mut growth = match polls {
            true => None,
            false => Growth::new(&watches, by_name),
        };
        if growth.is_some() {
            // What happened to a name before its watch began, nobody tells of: look at it once.
            watches.iter_mut().for_each(|watch| watch.unchanged = limit);
        }
        while !watches.is_empty() {
            let done = !pids.is_empty() && pids.iter().all(|&pid| bu_sys::process_gone(pid));
            for watch in &mut watches {
                let path = watch.path;
                if watch.file.is_none() || by_name && watch.unchanged >= limit {
                    watch.unchanged = 0;
                    let name = bu_quote::diagnostic(path);
                    // A FIFO that takes the place of the file is not waited for.
                    let new = File::options()
                        .read(true)
                        .custom_flags(bu_sys::OpenFlags::NONBLOCK as i32)
                        .open(path)
                        .and_then(|file| Ok((file.metadata()?, file)));
                    match new {
                        Ok((m, _)) if !followed(&m) => {
                            watch.file = None;
                            if !std::mem::replace(&mut watch.unfit, true) {
                                let end = if retry { "" } else { GIVING_UP };
                                let why = "has been replaced with an untailable file";
                                diag.error(format!("{name} {why}{end}"), 0);
                            }
                            failed |= !retry;
                            continue;
                        }
                        Ok((m, new)) => {
                            let old = watch.file.as_ref().map(File::metadata).transpose()?;
                            let change = if std::mem::take(&mut watch.unfit) {
                                "become accessible"
                            } else if old.is_some() {
                                "been replaced;  following new file"
                            } else {
                                "appeared;  following new file"
                            };
                            if old.is_none_or(|o| (o.dev(), o.ino()) != (m.dev(), m.ino())) {
                                diag.error(format!("{name} has {change}"), 0);
                                watch.file = Some(new);
                                if let Some(growth) = &growth {
                                    growth.add(path);
                                }
                            }
                        }
                        Err(e) => {
                            let reason = bu_diag::file_error(&e);
                            watch.unfit = false;
                            if watch.file.take().is_none() {
                                // This has been said.
                            } else if retry {
                                diag.error(format!("{name} has become inaccessible: {reason}"), 1);
                            } else {
                                let name = bu_diag::input_name(path);
                                diag.error(format!("{name}: {reason}"), 1);
                            }
                            failed |= !retry;
                            continue;
                        }
                    }
                }
                let Some(f) = &mut watch.file else { continue };
                if f.metadata()?.is_file() && f.metadata()?.len() < f.stream_position()? {
                    diag.error(format!("{}: file truncated", bu_diag::input_name(path)), 0);
                    f.rewind()?;
                }
                watch.unchanged = watch.unchanged.saturating_add(1);
                loop {
                    let n = match f.read(&mut buf) {
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock => 0,
                        n => n?,
                    };
                    if n == 0 {
                        break;
                    }
                    watch.unchanged = 0;
                    if headers && last != Some(watch.index) {
                        header(out, path, true)?;
                        last = Some(watch.index)
                    }
                    out.write_all(&buf[..n])?;
                }
                out.flush()?
            }
            if !retry {
                watches.retain(|w| w.file.is_some());
                if watches.is_empty() {
                    diag.error("no files remaining", 1);
                }
            }
            if done || watches.is_empty() {
                break;
            }
            let named = match &mut growth {
                Some(growth) => growth.wait(interval)?,
                None => {
                    bu_sys::wait_interval(interval)?;
                    false
                }
            };
            if named {
                watches.iter_mut().for_each(|watch| watch.unchanged = limit);
            }
        }
        Ok(())
    });
    diag.finish(result, failed.into())
}
use std::{
    collections::VecDeque,
    ffi::OsStr,
    fs::{self, File},
    io::{self, Read, Seek, Write},
    os::{
        fd::AsFd,
        unix::{
            ffi::OsStrExt,
            fs::{FileTypeExt, MetadataExt, OpenOptionsExt},
        },
    },
    path::Path,
    time::{Duration, Instant},
};
/// What the system tells of the files that are followed, so that new data does not wait for the
/// next look at them. That look stays, for a file system that tells nothing of what another
/// machine writes.
struct Growth {
    files: bu_sys::watch::Files,
    /// The last parts of the names, when a file is followed by its name.
    names: Vec<Vec<u8>>,
}
impl Growth {
    /// Nothing where the system cannot tell.
    fn new(watches: &[Watch<'_>], by_name: bool) -> Option<Self> {
        let files = bu_sys::watch::Files::new().ok()?;
        let mut names = vec![];
        for path in watches
            .iter()
            .filter(|_| by_name)
            .map(|watch| Path::new(watch.path))
        {
            let folder = path
                .parent()
                .filter(|folder| !folder.as_os_str().is_empty());
            // A folder that is not there is asked for at the next look.
            let _ = files.add_names(folder.unwrap_or(Path::new(".")));
            names.extend(path.file_name().map(|name| name.as_bytes().to_vec()));
        }
        let growth = Self { files, names };
        watches.iter().for_each(|watch| growth.add(watch.path));
        Some(growth)
    }
    fn add(&self, path: &OsStr) {
        let _ = self.files.add(Path::new(path));
    }
    /// Wait until a file changes, for so many nanoseconds at most, and say whether a name did.
    fn wait(&mut self, interval: u64) -> io::Result<bool> {
        let end = Instant::now().checked_add(Duration::from_nanos(interval));
        loop {
            let left = end.map_or(Duration::MAX, |end| {
                end.saturating_duration_since(Instant::now())
            });
            let left = left.as_nanos().div_ceil(1_000_000).min(i32::MAX as u128) as i32;
            if !bu_sys::terminal::poll_inputs(&[self.files.as_fd()], left)?[0] {
                return Ok(false);
            }
            let changes = self.files.next()?;
            let own = |name: &Vec<u8>| name.is_empty() || self.names.contains(name);
            let named = changes.iter().flatten().any(own);
            if named || changes.contains(&None) {
                return Ok(named);
            }
        }
    }
}
/// Whether a file of this kind can grow.
fn followed(m: &fs::Metadata) -> bool {
    let kind = m.file_type();
    kind.is_file() || kind.is_fifo() || kind.is_socket() || kind.is_char_device()
}
/// What is counted: bytes, or the ends of lines, which are this byte.
#[derive(Clone, Copy)]
enum Unit {
    Byte,
    End(u8),
}
impl Unit {
    fn count(self, text: &[u8]) -> usize {
        match self {
            Self::Byte => text.len(),
            Self::End(b) => bu_bytes::count_byte(text, b),
        }
    }
    /// The length of the first `count` units of `text`, or how many it has if there are fewer.
    fn length(self, text: &[u8], count: usize) -> Result<usize, usize> {
        match self {
            _ if count == 0 => Ok(0),
            Self::Byte if count <= text.len() => Ok(count),
            Self::Byte => Err(text.len()),
            Self::End(b) => bu_bytes::nth_byte(text, b, count).map(|at| at + 1),
        }
    }
}

enum Fault {
    Read(io::Error),
    Write(io::Error),
}
fn piece(input: &mut dyn Read, buf: &mut [u8]) -> Result<usize, Fault> {
    loop {
        match input.read(buf) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            result => return result.map_err(Fault::Read),
        }
    }
}
/// Copy all that follows the first `skip` units.
fn copy_from(
    input: &mut dyn Read,
    mut skip: usize,
    unit: Unit,
    buf: &mut [u8],
    out: &mut impl Write,
) -> Result<(), Fault> {
    loop {
        let text = match piece(input, buf)? {
            0 => return Ok(()),
            n => &buf[..n],
        };
        match unit.length(text, skip) {
            Ok(start) => {
                skip = 0;
                let result = out.write_all(&text[start..]).and_then(|()| out.flush());
                result.map_err(Fault::Write)?
            }
            Err(passed) => skip -= passed,
        }
    }
}
/// Copy the last `count` units of an input that has to be read to know its end.
fn copy_last(
    input: &mut dyn Read,
    count: usize,
    unit: Unit,
    out: &mut impl Write,
) -> Result<(), Fault> {
    // Whole blocks with the number of units in each. The first ones go when the rest
    // has enough.
    let mut blocks: VecDeque<(Vec<u8>, usize)> = VecDeque::new();
    let mut total = 0usize;
    let mut spare = Vec::new();
    // A terminal can give more after its end, so that is met once.
    let mut ended = false;
    while !ended {
        let mut block = std::mem::take(&mut spare);
        block.resize(bu_io::PIECE, 0);
        // A pipe can give little at a time, and memory goes by the block.
        let mut n = 0;
        while n < block.len() && !ended {
            let more = piece(input, &mut block[n..])?;
            ended = more == 0;
            n += more;
        }
        // An input whose last block was full ends here. An empty one would hide its last byte.
        if n == 0 {
            break;
        }
        block.truncate(n);
        let units = unit.count(&block);
        total += units;
        blocks.push_back((block, units));
        // One more than asked for, because the last line can lack its end.
        while let Some((_, first)) = blocks.front().filter(|(_, n)| total - n > count) {
            total -= first;
            spare = blocks
                .pop_front()
                .map(|(block, _)| block)
                .unwrap_or_default();
        }
    }
    let last = blocks.back().and_then(|(block, _)| block.last());
    let open = matches!(unit, Unit::End(b) if last.is_some_and(|&l| l != b));
    let mut skip = (total + usize::from(open)).saturating_sub(count);
    for (block, _) in &blocks {
        match unit.length(block, skip) {
            Ok(start) => {
                skip = 0;
                out.write_all(&block[start..]).map_err(Fault::Write)?
            }
            Err(passed) => skip -= passed,
        }
    }
    Ok(())
}

/// Pass over `skip` bytes of a file that has them.
fn seek_bytes(f: &mut File, end: u64, skip: usize) -> io::Result<bool> {
    let at = f.stream_position()?.saturating_add(skip as u64);
    if at > end {
        return Ok(false);
    }
    f.seek(io::SeekFrom::Start(at))?;
    Ok(true)
}
/// Go to the start of the last units of a file. A line that lacks its end is one too.
/// This never goes before the place where standard input was given. If the file turns
/// out to be shorter than its size, as some of the kernel's are, nothing moves.
fn seek_suffix(
    f: &mut File,
    end: u64,
    count: usize,
    bytes: bool,
    delimiter: u8,
) -> io::Result<bool> {
    use io::SeekFrom::Start;
    let floor = f.stream_position()?;
    if bytes && end <= bu_io::PIECE as u64 {
        return Ok(false);
    }
    if bytes || count == 0 {
        f.seek(Start(floor.max(end.saturating_sub(count as u64))))?;
        return Ok(true);
    }
    let mut left = count;
    let mut right = end;
    let mut buf = vec![0; bu_io::PIECE];
    while right > floor {
        // Blocks that start where the file system's do, but for the first.
        let size = match (right - floor) % buf.len() as u64 {
            0 => buf.len(),
            n => n as usize,
        };
        let start = right - size as u64;
        f.seek(Start(start))?;
        let block = &mut buf[..size];
        if let Err(e) = f.read_exact(block) {
            if e.kind() == io::ErrorKind::UnexpectedEof {
                f.seek(Start(floor))?;
                return Ok(false);
            }
            return Err(e);
        }
        if right == end && block.last() == Some(&delimiter) {
            // The end of the last line is not the start of another.
            left = left.saturating_add(1)
        }
        match bu_bytes::nth_last_byte(block, delimiter, left) {
            Ok(at) => {
                f.seek(Start(start + at as u64 + 1))?;
                return Ok(true);
            }
            Err(passed) => left -= passed,
        }
        right = start;
    }
    f.seek(Start(floor))?;
    Ok(true)
}
const GIVING_UP: &str = "; giving up on this name";
struct Watch<'a> {
    path: &'a OsStr,
    file: Option<File>,
    /// Whether something that cannot be followed, such as a folder, has the name.
    unfit: bool,
    index: usize,
    unchanged: u64,
}
fn label(path: &OsStr) -> bu_quote::Quoted {
    if path == "-" {
        "'standard input'".into()
    } else {
        bu_quote::diagnostic(path)
    }
}
fn header(out: &mut impl Write, path: &OsStr, separator: bool) -> io::Result<()> {
    if separator {
        writeln!(out)?
    }
    out.write_all(b"==> ")?;
    out.write_all(if path == "-" {
        b"standard input"
    } else {
        path.as_encoded_bytes()
    })?;
    out.write_all(b" <==\n")
}

/// A terminal gives more after the end that was typed.
#[cfg(test)]
struct Typed(Vec<&'static [u8]>);
#[cfg(test)]
impl Read for Typed {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.pop().expect("the end was read").read(buf)
    }
}
#[test]
fn the_end_of_an_input_is_read_once() {
    let mut out = Vec::new();
    let mut typed = Typed(vec![b"", b"b\n", b"a\n"]);
    let done = copy_last(&mut typed, 1, Unit::End(b'\n'), &mut out);
    assert!(done.is_ok());
    assert_eq!(out, b"b\n");
}
