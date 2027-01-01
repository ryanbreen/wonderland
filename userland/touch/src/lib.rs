#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_opt::{Arg, Spec};
use bu_time::{Timestamp, Zone};
use std::ffi::OsStr;
use std::fs::{self, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

const DIAG: Diagnostics<'static> = Diagnostics("touch");
const HELP: &str = "Usage: touch [OPTION]... FILE...
Update timestamps, creating absent files by default. Use - for stdout.
  -a, -m                  Select access time, modification time or both
      --time=WORD         Select access (atime, use) or modify (mtime)
  -c, --no-create         Leave missing names alone
  -h, --no-dereference    Update the link itself without creating it
  -d, --date=WHEN         Interpret WHEN relative to now or the reference
  -r, --reference=FILE    Start from FILE's two timestamps
  -t [[CC]YY]MMDDhhmm[.ss]  Use local calendar time
  -f                      Accepted for compatibility
      --help              Display this guide
      --version           Display the release
";
const OPTIONS: &[Spec] = &[
    Spec::new("-a", Some('a'), Arg::Flag),
    Spec::new("-m", Some('m'), Arg::Flag),
    Spec::new("-f", Some('f'), Arg::Flag),
    Spec::new("no-create", Some('c'), Arg::Flag),
    Spec::new("no-dereference", Some('h'), Arg::Flag),
    Spec::new("date", Some('d'), Arg::Required),
    Spec::new("reference", Some('r'), Arg::Required),
    Spec::new("-t", Some('t'), Arg::Required),
    Spec::new("time", None, Arg::Required),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];

type Stamp = (i64, i64);
// The kernel resolves NOW atomically. OMIT avoids losing concurrent changes.
const NOW: Stamp = (0, 0x3fff_ffff);
const OMIT: Stamp = (0, 0x3fff_fffe);

/// Make a file that is not there, whose times are then the time of this call. The kernel of
/// Linux makes one without opening it.
fn make(path: &Path) -> io::Result<()> {
    const REGULAR: u32 = 0o100000;
    let entry = bu_sys::Entry {
        parent: None,
        name: path,
    };
    if cfg!(target_os = "linux") {
        entry.make_node(REGULAR | 0o666, 0)
    } else {
        entry.create_new(0o666).map(drop)
    }
}

/// `missing` says whether the last name was not there. The next one often is not either.
fn update(
    path: &Path,
    [a, m]: [Stamp; 2],
    no_create: bool,
    link: bool,
    missing: &mut bool,
) -> Result<(), (&'static str, io::Error)> {
    if path == Path::new("-") {
        return match bu_sys::stdout_ready() {
            // As in the original, one that is closed is a file that is not there.
            Err(_) if no_create => Ok(()),
            ready => ready.and_then(|()| bu_sys::datetime::set_fd_times(1, a, m)),
        }
        .map_err(|e| ("setting times of", e));
    }
    // Whatever this fails for, the calls below find out and say.
    if std::mem::take(missing) && [a, m].iter().all(|t| [NOW, OMIT].contains(t)) {
        *missing = make(path).is_ok();
        if *missing {
            return Ok(());
        }
    }
    match bu_sys::set_file_times(path, a, m, link) {
        Ok(()) => return Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound && no_create => return Ok(()),
        Err(e) if e.kind() != io::ErrorKind::NotFound || link => {
            // The original opens a file for writing first, and says why that failed. A
            // directory is not opened.
            let name = path.as_os_str().as_encoded_bytes();
            let opens = !no_create && !link && !name.ends_with(b"/") && !path.is_dir();
            let refused = opens.then(|| bu_sys::check_access(name, bu_sys::Access::WRITE));
            return Err(match refused {
                Some(Err(reason)) => ("cannot touch", reason),
                _ => ("setting times of", e),
            });
        }
        Err(_) => *missing = true,
    }
    if path.as_os_str().as_encoded_bytes().ends_with(b"/") {
        return Err(("setting times of", io::Error::from_raw_os_error(2)));
    }
    // Keep the descriptor through the update so a rename cannot redirect it.
    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .map_err(|e| ("cannot touch", e))?;
    bu_sys::datetime::set_fd_times(file.as_raw_fd(), a, m).map_err(|e| ("setting times of", e))
}

fn legacy_stamp(word: &OsStr) -> Option<(&str, String)> {
    let text = word.to_str()?;
    if !matches!(text.len(), 8 | 10) || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let tz = std::env::var_os("TZ");
    let zone = Zone::load(match tz.as_deref() {
        Some(v) => Some(v.to_str()?),
        None => None,
    })
    .ok()?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
    let base = Timestamp::new(now.as_secs() as i64, 0).ok()?;
    let time = zone.parse_numeric(text, base, false).ok()?;
    let year = zone.format(time, "%Y").ok()?.parse::<i32>().ok()?;
    (1969..=1999)
        .contains(&year)
        .then(|| (text, format!("{year}{}.00", &text[..8])))
}

type Times = [(i64, i64); 2];

/// The times that the words of -t (NUMERIC) or -d mean, from TIMES on.
fn resolve(input: &OsStr, numeric: bool, mut times: Times) -> Result<Times, ExitCode> {
    let Some(input) = input.to_str() else {
        return Err(DIAG.error(
            format!("invalid date format {}", bu_quote::locale(input)),
            1,
        ));
    };
    let tz = std::env::var_os("TZ");
    let zone = match Zone::load(match tz.as_deref() {
        Some(value) => match value.to_str() {
            Some(v) => Some(v),
            None => {
                return Err(DIAG.error(
                    format!("invalid time zone {}", bu_quote::diagnostic(value)),
                    1,
                ))
            }
        },
        None => None,
    }) {
        Ok(z) => z,
        Err(_) => return Err(DIAG.error("invalid time zone", 1)),
    };
    for stamp in &mut times {
        let result = Timestamp::new(stamp.0, stamp.1 as u32).and_then(|base| {
            if numeric {
                if let Some(prefix) = input.strip_suffix(".60") {
                    zone.parse_numeric(&format!("{prefix}.59"), base, true)
                        .and_then(|t| Timestamp::new(t.seconds() + 1, 0))
                } else {
                    zone.parse_numeric(input, base, true)
                }
            } else {
                zone.parse(input, base)
            }
        });
        match result {
            Ok(time) => *stamp = (time.seconds(), i64::from(time.nanoseconds())),
            Err(_) => {
                return Err(DIAG.error(
                    format!("invalid date format {}", bu_quote::locale(input)),
                    1,
                ));
            }
        }
    }
    Ok(times)
}

pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    if let Err(e) = bu_sys::default_sigpipe() {
        return DIAG.error(e, 1);
    }
    let args: Vec<_> = argv.skip(1).collect();
    let (mut parsed, rest) = bu_opt::getopt_partial(OPTIONS, &args);
    let Ok(now) = SystemTime::now().duration_since(UNIX_EPOCH) else {
        return DIAG.error("clock out of range", 1);
    };
    let now = (now.as_secs() as i64, now.subsec_nanos() as i64);
    let (mut access, mut modify, mut no_create, mut link) = (false, false, false, false);
    let (mut numeric, mut date, mut reference) = (None, None, None);
    for opt in parsed.options {
        let arg = opt.value.unwrap_or(OsStr::new(""));
        match opt.name {
            "-a" => access = true,
            "-m" => modify = true,
            "-f" => (),
            "no-create" => no_create = true,
            "no-dereference" => link = true,
            "time" => {
                let word = arg.as_encoded_bytes();
                if !word.is_empty()
                    && ["access", "atime", "use"]
                        .iter()
                        .any(|s| s.as_bytes().starts_with(word))
                {
                    access = true;
                } else if !word.is_empty()
                    && ["modify", "mtime"]
                        .iter()
                        .any(|s| s.as_bytes().starts_with(word))
                {
                    modify = true;
                } else {
                    let description =
                        "Valid arguments are:\n  - ‘atime’, ‘access’, ‘use’\n  - ‘mtime’, ‘modify’";
                    let quoted = bu_quote::locale(arg);
                    return DIAG.usage(
                        format!("invalid argument {quoted} for ‘--time’\n{description}"),
                        1,
                    );
                }
            }
            // The time of each -t is looked at, also where a later one takes its place.
            "-t" => match resolve(arg, true, [now; 2]) {
                Ok(_) => numeric = Some(arg),
                Err(code) => return code,
            },
            "date" => date = Some(arg),
            "reference" => reference = Some(arg),
            "help" => return DIAG.report_help(HELP, 0),
            "version" => return DIAG.report_version(env!("CARGO_PKG_VERSION"), 0),
            _ => unreachable!(),
        }
    }
    if let Err(e) = rest {
        return DIAG.usage_os(&e, 1);
    }
    if numeric.is_some() && (date.is_some() || reference.is_some()) {
        return DIAG.usage("cannot specify times from more than one source", 1);
    }
    // The pre-2001 syntax is ambiguous with a numeric filename. A date
    // outside the documented year range remains a file operand.
    let old;
    if numeric.is_none()
        && date.is_none()
        && reference.is_none()
        && parsed.operands.len() >= 2
        && std::env::var("_POSIX2_VERSION").as_deref() == Ok("199209")
    {
        if let Some((original, stamp)) = legacy_stamp(parsed.operands[0]) {
            DIAG.error(
                format!("warning: 'touch {original}' is obsolete; use 'touch -t {stamp}'"),
                0,
            );
            old = stamp;
            numeric = Some(OsStr::new(&old));
            parsed.operands.remove(0);
        }
    }
    let mut times = [NOW; 2];
    if let Some(name) = reference {
        let metadata = if link {
            fs::symlink_metadata(name)
        } else {
            fs::metadata(name)
        };
        match metadata {
            Ok(st) => times = [(st.atime(), st.atime_nsec()), (st.mtime(), st.mtime_nsec())],
            Err(e) => {
                return DIAG.error(
                    format!(
                        "failed to get attributes of {}: {}",
                        bu_quote::diagnostic(name),
                        bu_diag::file_error(&e)
                    ),
                    1,
                )
            }
        }
    }
    if let Some(input) = numeric.or(date) {
        if reference.is_none() {
            times = [now; 2];
        }
        match resolve(input, numeric.is_some(), times) {
            Ok(found) => times = found,
            Err(code) => return code,
        }
    }
    if parsed.operands.is_empty() {
        return DIAG.usage("missing file operand", 1);
    }
    if access != modify {
        times[usize::from(access)] = OMIT;
    }
    let mut result = ExitCode::SUCCESS;
    let mut missing = false;
    for name in parsed.operands {
        if let Err((context, e)) = update(Path::new(name), times, no_create, link, &mut missing) {
            result = DIAG.error(
                format!(
                    "{context} {}: {}",
                    bu_quote::diagnostic(name),
                    bu_diag::file_error(&e)
                ),
                1,
            );
        }
    }
    result
}
