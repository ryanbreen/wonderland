#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_nls::Numbers;
use bu_opt::{Arg, Spec};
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
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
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
        .unwrap_or_else(|| bu_quote::diagnostic(value))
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
    if matches!(args.len(), 1 | 2) || matches!(args.as_slice(), [_, sep, _] if sep == "--") {
        let word = &mut args[0];
        if let Some(option) = word.to_str().and_then(|s| traditional(s, version)) {
            *word = option.into();
        }
    }
    let parsed = match bu_opt::getopt_long(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => {
            // -NUM is an option only on its own or with one file.
            return match e.strip_prefix("invalid option -- '") {
                Some(c) if c.starts_with(|c: char| c.is_ascii_digit()) => diag.error(
                    format!(
                        "option used in invalid context -- {}",
                        c.trim_end_matches('\'')
                    ),
                    1,
                ),
                _ => diag.usage(e, 1),
            };
        }
    };
    for opt in &parsed.options {
        match opt.name {
            "help" => return diag.report_help(HELP, 0),
            "version" => return diag.report_version(env!("CARGO_PKG_VERSION"), 0),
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
                special = value.starts_with('+');
                let unsigned = value.strip_prefix('-').unwrap_or(&value);
                let digits = unsigned.strip_prefix('+').unwrap_or(unsigned).trim_start();
                count = match number(digits) {
                    Some(n) if special || !unsigned.starts_with('+') => n,
                    _ => {
                        let unit = if bytes { "bytes" } else { "lines" };
                        return diag.error(format!("invalid number of {unit}: ‘{unsigned}’"), 1);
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
                _ => return diag.error(format!("invalid PID: ‘{}’", text(o.value)), 1),
            },
            "sleep-interval" => match Numbers::current().plain(&text(o.value)).parse::<f64>() {
                Ok(n) if n >= 0. => interval = ((n * 1e9) as u64).max(1_000_000),
                _ => {
                    return diag
                        .error(format!("invalid number of seconds: ‘{}’", text(o.value)), 1);
                }
            },
            "max-unchanged-stats" => match all_digits(&text(o.value)) {
                Some(n) => limit = n,
                None => {
                    return diag.error(
                        format!(
                            "invalid maximum number of unchanged stats between opens: ‘{}’",
                            text(o.value)
                        ),
                        1,
                    );
                }
            },
            _ => {}
        }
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
    let mut failed = false;
    let result = bu_diag::stdout(|out| {
        let mut watches = Vec::new();
        let mut last = None;
        'operands: for (index, path) in files.into_iter().enumerate() {
            let stdin = path == "-";
            if stdin && by_name {
                return Err(io::Error::other("cannot follow '-' by name"));
            }
            let mut file = if stdin {
                let own = bu_sys::stdin_file().and_then(|f| Ok((f.metadata()?.is_file(), f)));
                match own {
                    Ok((regular, f)) => (regular && (follow || !special)).then_some(f),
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
            if !special {
                if let Some(f) = file.as_mut() {
                    let meta = f.metadata()?;
                    if meta.is_file() && meta.len() != 0 {
                        seek_suffix(f, meta.len(), count, bytes, delimiter)?;
                    }
                }
            }
            let input: &mut dyn Read = match &mut file {
                Some(f) => f,
                None => &mut io::stdin().lock(),
            };
            if special {
                let mut remaining = count.saturating_sub(1);
                let mut buf = [0; 32768];
                loop {
                    let n = match input.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => n,
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                        Err(e) => {
                            diag.error(
                                format!(
                                    "error reading {}: {}",
                                    label(path),
                                    bu_diag::file_error(&e)
                                ),
                                1,
                            );
                            failed = true;
                            continue 'operands;
                        }
                    };
                    let mut i = 0;
                    while remaining > 0 && i < n {
                        if bytes || buf[i] == delimiter {
                            remaining -= 1
                        }
                        i += 1
                    }
                    out.write_all(&buf[i..n])?;
                    out.flush()?
                }
            } else {
                let mut buffer = VecDeque::new();
                let mut records = 0usize;
                let mut buf = [0; 32768];
                loop {
                    let n = match input.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => n,
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                        Err(e) => {
                            out.flush()?;
                            diag.error(
                                format!(
                                    "error reading {}: {}",
                                    label(path),
                                    bu_diag::file_error(&e)
                                ),
                                1,
                            );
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
                            continue 'operands;
                        }
                    };
                    if count == 0 {
                        continue;
                    }
                    for &b in &buf[..n] {
                        if bytes || buffer.is_empty() || buffer.back() == Some(&delimiter) {
                            records += 1
                        }
                        buffer.push_back(b);
                        while records > count {
                            let oldest = buffer.pop_front();
                            if bytes || oldest == Some(delimiter) {
                                records -= 1
                            }
                        }
                    }
                }
                let (left, right) = buffer.as_slices();
                out.write_all(left)?;
                out.write_all(right)?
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
                                watch.file = Some(new)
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
                let mut buf = [0; 32768];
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
            bu_sys::wait_interval(interval)?;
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
    os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt},
};
/// Whether a file of this kind can grow.
fn followed(m: &fs::Metadata) -> bool {
    let kind = m.file_type();
    kind.is_file() || kind.is_fifo() || kind.is_socket() || kind.is_char_device()
}
// Scan backwards from the last byte, ignoring a final record terminator.
// Never seek before the caller's starting position on redirected input.
fn seek_suffix(
    f: &mut File,
    end: u64,
    mut count: usize,
    bytes: bool,
    delimiter: u8,
) -> io::Result<()> {
    use io::SeekFrom::Start;
    let floor = f.stream_position()?;
    if bytes || count == 0 {
        f.seek(Start(floor.max(end.saturating_sub(count as u64))))?;
        return Ok(());
    }
    let mut right = end;
    let mut buf = [0; 32768];
    while right > floor {
        let left = floor.max(right.saturating_sub(buf.len() as u64));
        f.seek(Start(left))?;
        let block = &mut buf[..(right - left) as usize];
        f.read_exact(block)?;
        for (i, &b) in block.iter().enumerate().rev() {
            let after = left + i as u64 + 1;
            if b == delimiter && after != end {
                count -= 1;
                if count == 0 {
                    f.seek(Start(after))?;
                    return Ok(());
                }
            }
        }
        right = left;
    }
    f.seek(Start(floor))?;
    Ok(())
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
fn label(path: &OsStr) -> String {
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
