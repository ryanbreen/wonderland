//! faillock(8): the failed attempts that the module pam_faillock has counted, and an end to
//! a lock. The forms and the statuses are those of Debian 13's faillock, seen from outside.
#![forbid(unsafe_code)]
use bu_opt::{Arg, Spec};
use bu_pam::modules::{Attempt, Settings, Tally};
use bu_sys::accounts::database;
use std::{
    ffi::{OsStr, OsString},
    fs,
    io::{self, Write},
    os::unix::ffi::OsStrExt,
    path::Path,
    process::ExitCode,
};

const NAME: &str = "faillock";
const HELP: &str = "Usage: faillock [--conf FILE] [--dir DIRECTORY] [--user USER] [--reset]
Show the failed logins that pam_faillock counts, of every user or of one.

      --conf FILE      read the settings from FILE, and not from
                       /etc/security/faillock.conf
      --dir DIRECTORY  look in DIRECTORY, whatever the settings say
      --user USER      show or clear only the failures of USER
      --reset          clear the failures, which ends a lock
      --legacy-output  show one line for each user, with the number of failures
                       and the last one
      --help           show this help
      --version        show the version
";
const SPECS: &[Spec] = &[
    Spec::new("conf", None, Arg::Required),
    Spec::new("dir", None, Arg::Required),
    Spec::new("user", None, Arg::Required),
    Spec::new("reset", None, Arg::Flag),
    Spec::new("legacy-output", None, Arg::Flag),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];

fn complain(parts: &[&[u8]]) {
    let line = [&[NAME.as_bytes(), b": "], parts, &[b"\n"]].concat().concat();
    let _ = io::stderr().lock().write_all(&line);
}

/// The last second that has a year of four digits. A later time comes from a damaged file.
const LAST: u64 = 253_402_300_799;

/// The time and where the attempt came from. A name from the network could have bytes that
/// mean something to a terminal.
fn shown(attempt: &Attempt, zone: &bu_time::Zone) -> Option<(String, Vec<u8>)> {
    let seconds = i64::try_from(attempt.time).ok().filter(|_| attempt.time <= LAST)?;
    let source = attempt.source.iter().map(|&b| if b.is_ascii_control() { b'?' } else { b });
    Some((bu_utmp::date(zone, seconds, "%Y-%m-%d %H:%M:%S"), source.collect()))
}

/// What to do with the file of each user.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Work {
    Reset,
    List,
    /// One line for each user.
    Count,
}

/// Do it for one user, with a status for the caller.
fn one(folder: &Path, name: &[u8], work: Work, zone: &bu_time::Zone, out: &mut Vec<u8>) -> Result<(), u8> {
    let Some(user) = database::user(name) else {
        complain(&[b"Error no such user: ", name]);
        return Err(1);
    };
    let tally = Tally::open(folder, &user, false).and_then(|tally| match tally {
        // A file that is empty already needs no right to write to it.
        Some(tally) if work == Work::Reset && !tally.attempts.is_empty() => {
            drop(tally);
            Tally::open(folder, &user, true)?.map_or(Ok(()), |mut tally| tally.clear()).map(|()| None)
        }
        tally => Ok(tally),
    });
    let tally = tally.map_err(|error| {
        let why = bu_diag::file_error(&error);
        complain(&[b"Error opening the tally file for ", name, b": ", why.as_bytes()]);
        3
    })?;
    if work == Work::Reset {
        return Ok(());
    }
    let mut rows = Vec::new();
    for attempt in tally.iter().flat_map(|tally| &tally.attempts) {
        match shown(attempt, zone) {
            Some(row) => rows.push((attempt, row)),
            None if work == Work::Count => {}
            None => complain(&[b"Invalid timestamp in the tally record"]),
        }
    }
    if work == Work::Count {
        bu_utmp::column(out, &name[..name.len().min(15)], 15);
        let count = tally.as_ref().map_or(0, |tally| tally.attempts.len());
        out.extend_from_slice(format!(" {count:5}").as_bytes());
        if let Some((_, (date, source))) = rows.last() {
            out.extend_from_slice(format!("       {date}    ").as_bytes());
            out.extend_from_slice(source);
        }
        out.push(b'\n');
        return Ok(());
    }
    out.extend_from_slice(name);
    out.extend_from_slice(b":\n");
    out.extend_from_slice(format!("{:<19} {:<5} {:<48} Valid\n", "When", "Type", "Source").as_bytes());
    for (attempt, (date, source)) in rows {
        out.extend_from_slice(format!("{date} {:<5} ", attempt.origin()).as_bytes());
        bu_utmp::column(out, &source, 52);
        out.extend_from_slice(if attempt.is_valid() { b" V\n" } else { b" I\n" });
    }
    Ok(())
}

fn run(args: &[OsString]) -> Result<u8, String> {
    let parsed = bu_opt::getopt_long(SPECS, args)?;
    let has = |name: &str| parsed.options.iter().any(|option| option.name == name);
    let value = |name: &str| parsed.options.iter().rev().find(|option| option.name == name).and_then(|option| option.value);
    if has("help") {
        bu_sys::print!("{HELP}");
        return Ok(0);
    }
    if has("version") {
        bu_sys::println!("{NAME} (Wonderland) {}", env!("CARGO_PKG_VERSION"));
        return Ok(0);
    }
    if let Some(extra) = parsed.operands.first() {
        return Err(format!("extra operand '{}'", extra.to_string_lossy()));
    }
    let conf = value("conf").map(OsStr::to_string_lossy);
    let settings = Settings::read(conf.as_deref(), &mut |wrong| complain(&[wrong.as_bytes()]));
    let settings = settings.or_else(|error| match error.kind() {
        // Without the file the usual settings hold.
        io::ErrorKind::NotFound => Ok(Settings::default()),
        _ => Err(format!("{}: {}", conf.as_deref().unwrap_or(Settings::FILE), bu_diag::file_error(&error))),
    })?;
    let folder = value("dir").map_or(settings.folder.as_path(), Path::new);
    let work = match () {
        () if has("reset") => Work::Reset,
        () if has("legacy-output") => Work::Count,
        () => Work::List,
    };
    let zone = bu_utmp::zone();
    let mut out = Vec::new();
    if work == Work::Count {
        out.extend_from_slice(b"Login           Failures    Latest failure         From\n");
    }
    let status = match value("user") {
        Some(name) => one(folder, name.as_bytes(), work, &zone, &mut out).err().unwrap_or(0),
        None => {
            let names = fs::read_dir(folder).and_then(|entries| entries.map(|entry| Ok(entry?.file_name())).collect());
            let mut names: Vec<OsString> = match names {
                Ok(names) => names,
                Err(error) => {
                    let why = bu_diag::file_error(&error);
                    complain(&[b"Error reading tally directory: ", why.as_bytes()]);
                    return Ok(2);
                }
            };
            names.sort();
            // The others count whatever is wrong with one.
            for name in names.iter().filter(|name| !name.as_bytes().starts_with(b".")) {
                let _ = one(folder, name.as_bytes(), work, &zone, &mut out);
            }
            0
        }
    };
    let written = bu_diag::stdout(|to| to.write_all(&out));
    written.map_err(|error| format!("write error: {}", bu_diag::file_error(&error)))?;
    Ok(status)
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let args: Vec<OsString> = argv.skip(1).collect();
    match run(&args) {
        Ok(status) => status.into(),
        Err(why) => {
            complain(&[why.as_bytes()]);
            1.into()
        }
    }
}

#[test]
fn help_lists_every_option() {
    assert!(bu_opt::unlisted(SPECS, HELP).is_empty());
}
