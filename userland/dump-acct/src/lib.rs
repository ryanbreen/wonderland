//! dump-acct(8): print process accounting records (acct(5) version 3, as
//! Breenix K55 writes them) one per line, or copy them raw.
#![forbid(unsafe_code)]
use bu_acct::{Clock, Record, Terminals};
use bu_opt::{Arg::*, Spec};
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, Read, Write},
    os::unix::ffi::OsStrExt,
    process::ExitCode,
};

const NAME: &str = "dump-acct";
const HELP: &str = "Usage: dump-acct [OPTION]... FILE...
Print the process accounting records in each FILE (- for standard input),
one per line, with fields separated by '|'.

  -r, --reverse      print each file's records last first
  -R, --raw          copy the records unparsed
  -n, --num NUMBER   stop after NUMBER records in all
      --byteswap     with --raw, write each field in the other byte order
      --format 3     with --raw, the record version to write (only 3)
      --ahz HZ       accepted; version 3 records always count 100 ticks a second
  -h, --help         show this help and exit
      --version      show the version and exit

The fields are the command, the version, user, system, and elapsed ticks,
the user and group IDs, average memory in kilobytes, characters
transferred, the process and parent IDs, the flags (SFCDX), the exit
status, the terminal, and the start time.
The system's process accounting file is /var/log/account/pacct.
";

const TABLE: [Spec; 8] = [
    Spec::new("reverse", Some('r'), Flag),
    Spec::new("raw", Some('R'), Flag),
    Spec::new("num", Some('n'), Required),
    Spec::new("byteswap", None, Flag),
    Spec::new("format", None, Required),
    Spec::new("ahz", None, Required),
    Spec::new("help", Some('h'), Flag),
    Spec::new("version", None, Flag),
];

#[derive(Default)]
struct Settings {
    reverse: bool,
    raw: bool,
    limit: Option<u64>,
    byteswap: bool,
}

/// Drop unknown long options with a warning, as the reference does; any
/// other option error ends the run.
fn known_words(args: &[OsString], err: &mut dyn Write) -> Vec<OsString> {
    let mut kept = Vec::new();
    let mut words = args.iter();
    while let Some(word) = words.next() {
        if word == "--" {
            kept.push(word.clone());
            kept.extend(words.cloned());
            break;
        }
        let bytes = word.as_bytes();
        if let Some(body) = bytes.strip_prefix(b"--") {
            match bu_opt::long_option(&TABLE, body) {
                Err(message) => {
                    let _ = writeln!(err, "{NAME}: {}", message.to_string_lossy());
                    continue;
                }
                Ok((_, Required)) if !body.contains(&b'=') => {
                    kept.push(word.clone());
                    if let Some(value) = words.next() {
                        kept.push(value.clone());
                    }
                    continue;
                }
                Ok(_) => {}
            }
        } else if bytes.len() > 1 && bytes[0] == b'-' && bytes.ends_with(b"n") {
            // -n's value is the next word, which may look like an option.
            kept.push(word.clone());
            if let Some(value) = words.next() {
                kept.push(value.clone());
            }
            continue;
        }
        kept.push(word.clone());
    }
    kept
}

fn usage_error(err: &mut dyn Write, message: &str) -> u8 {
    let _ = writeln!(err, "{NAME}: {message}\nTry '{NAME} --help' for more information.");
    1
}

/// One file's records, or nothing when it cannot be read.
fn load(path: &OsStr, err: &mut dyn Write) -> Vec<Record> {
    let mut data = Vec::new();
    if path == "-" {
        let _ = io::stdin().lock().read_to_end(&mut data);
    } else {
        match File::open(path) {
            // A directory opens but does not read; it holds no records.
            Ok(mut file) => {
                let _ = file.read_to_end(&mut data);
            }
            Err(e) => {
                let _ = writeln!(err, "{}", bu_acct::open_message(path, &e));
                return Vec::new();
            }
        }
    }
    bu_acct::records(&data).0
}

/// One record as a line of `|`-separated fields.
pub fn line(r: &Record, terminals: &mut Terminals, clock: &Clock) -> Vec<u8> {
    let mut out = bu_acct::pad(&r.comm, 16);
    let tail = format!(
        "|v{}|{:9.2}|{:9.2}|{:9.2}|{:6}|{:6}|{:9.2}|{:9.2}|{:8}|{:8}|{}|{:8}|",
        r.version,
        r.utime as f64,
        r.stime as f64,
        f64::from(r.etime),
        r.uid,
        r.gid,
        r.mem as f64,
        r.io as f64,
        r.pid,
        r.ppid,
        r.flags(),
        r.exitcode >> 8,
    );
    out.extend_from_slice(tail.as_bytes());
    out.extend_from_slice(&bu_acct::pad(&terminals.name(r.tty), 8));
    out.push(b'|');
    out.extend_from_slice(clock.ctime(r.btime).as_bytes());
    out.push(b'\n');
    out
}

pub fn run(args: &[OsString], out: &mut dyn Write, err: &mut dyn Write) -> u8 {
    let args = known_words(args, err);
    let parsed = match bu_opt::getopt_native(&TABLE, &args) {
        Ok(p) => p,
        Err(reason) => return usage_error(err, &reason.to_string_lossy()),
    };
    let mut settings = Settings::default();
    let mut format = 3;
    for option in &parsed.options {
        let value = option.value.unwrap_or_default();
        match option.name {
            "help" => {
                let _ = out.write_all(HELP.as_bytes());
                return 0;
            }
            "version" => {
                let _ = writeln!(out, "{}", bu_diag::version_line(NAME, env!("CARGO_PKG_VERSION")));
                return 0;
            }
            "reverse" => settings.reverse = true,
            "raw" => settings.raw = true,
            "byteswap" => settings.byteswap = true,
            "format" => format = bu_acct::atoi(value),
            "num" => match bu_acct::atoi(value) {
                n if n > 0 => settings.limit = Some(n as u64),
                _ => {
                    let _ = writeln!(err, "{NAME}: number of lines to print must be positive and non-zero");
                    return 1;
                }
            },
            _ => {}
        }
    }
    if settings.raw && format != 3 {
        let _ = writeln!(err, "{NAME}: cannot write version {format} records; only version 3 is supported");
        return 1;
    }
    if parsed.operands.is_empty() {
        return usage_error(err, "no accounting file named");
    }
    let mut terminals = Terminals::new();
    let clock = Clock::new();
    let mut left = settings.limit;
    for path in &parsed.operands {
        let mut records = load(path, err);
        if settings.reverse {
            records.reverse();
        }
        for r in &records {
            if left == Some(0) {
                return 0;
            }
            let bytes = match (settings.raw, settings.byteswap) {
                (true, true) => r.byteswapped().to_vec(),
                (true, false) => r.raw.to_vec(),
                (false, _) => line(r, &mut terminals, &clock),
            };
            if out.write_all(&bytes).is_err() {
                return 1;
            }
            left = left.map(|n| n - 1);
        }
    }
    0
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::restore_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();
    let status = run(&args, &mut io::stdout().lock(), &mut io::stderr().lock());
    if io::stdout().flush().is_err() {
        return ExitCode::FAILURE;
    }
    status.into()
}

#[cfg(test)]
mod tests;
