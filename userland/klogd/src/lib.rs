//! klogd
#![forbid(unsafe_code)]
use bu_opt::{Arg, Parsed, Spec};
use std::{
    ffi::{OsStr, OsString},
    io::{self, Write},
    os::unix::ffi::OsStrExt,
    process::ExitCode,
};
const OPTIONS: &[Spec] = &[
    Spec::new("console", Some('c'), Arg::Required),
    Spec::new("no-detach", Some('n'), Arg::Flag),
    Spec::new("file", Some('f'), Arg::Required),
    Spec::new("input", None, Arg::Required),
    Spec::new("state", None, Arg::Required),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];
const HELP:&str="Usage: klogd [-n] [-c LEVEL] [-f FILE] [--state CURSOR]\nForward kernel records to the local log socket. Stay attached with -n.\n-c sets the console level (1 through 8). Use -f - for stdout and --input - for saved device records.\n--state CURSOR follows the kernel's sequenced snapshots into the bounded file family -f FILE, keeping its place in CURSOR.";
mod cursor;
#[cfg(target_os = "linux")]
mod kernel;
fn bad(s: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, s.to_owned())
}
pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();
    let parsed = match bu_opt::getopt_native(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => {
            let mut out = io::stderr().lock();
            let _ = out.write_all(b"klogd: ");
            let _ = out.write_all(e.as_bytes());
            let _ = writeln!(out);

            return ExitCode::from(1);
        }
    };
    for o in &parsed.options {
        match o.name {
            "help" => return bu_sys::finish("klogd", writeln!(bu_sys::stdout(), "{HELP}")),
            "version" => {
                return bu_sys::finish(
                    "klogd",
                    writeln!(
                        bu_sys::stdout(),
                        "{}",
                        bu_diag::version_line("klogd", env!("CARGO_PKG_VERSION"))
                    ),
                )
            }
            _ => (),
        }
    }
    // The level is checked before anything else runs, and the refused value is
    // echoed back byte for byte inside the angle brackets.
    if let Some(v) = parsed
        .options
        .iter()
        .rev()
        .find(|o| o.name == "console")
        .and_then(|o| o.value)
    {
        if console_level(v).is_none() {
            let mut out = io::stderr().lock();
            let _ = out.write_all(b"klogd: Invalid console logging level <");
            let _ = out.write_all(v.as_bytes());
            let _ = out.write_all(b"> specified.\n");
            return ExitCode::from(1);
        }
    }
    match run(parsed, &args) {
        Ok(n) => ExitCode::from(n),
        Err(e) => {
            let _ = writeln!(io::stderr(), "klogd: {}", bu_diag::file_error(&e));
            ExitCode::from(1)
        }
    }
}

use bu_sys::klog::{self, Control};
use std::{
    fs::{File, OpenOptions},
    io::{BufRead, Read},
    path::Path,
};
fn run(p: Parsed<'_>, args: &[OsString]) -> io::Result<u8> {
    // A service outlives whoever reads its messages.
    bu_sys::ignore_sigpipe()?;
    let value = |s| {
        p.options
            .iter()
            .rev()
            .find(|o| o.name == s)
            .and_then(|o| o.value)
    };
    let state = value("state");
    if !p.operands.is_empty() || state.is_none() && value("input").is_some_and(|v| v != "-") {
        return Err(bad("unexpected argument"));
    }
    if state.is_some() && value("file").is_none_or(|f| f == "-") {
        return Err(bad("--state needs -f FILE"));
    }
    if cfg!(target_os = "freebsd") && state.is_none() && value("input").is_none() {
        return Err(bad("not supported on FreeBSD, whose syslogd reads the kernel log"));
    }
    let level = value("console").and_then(console_level);
    #[cfg(target_os = "linux")]
    let running = match (state, value("input")) {
        (None, None) => Some(kernel::Running::claim()?),
        _ => None,
    };
    if !p.options.iter().any(|o| o.name == "no-detach") {
        #[cfg(target_os = "linux")]
        drop(running);
        detach(args)?;
        return Ok(0);
    }
    if let Some(level) = level {
        klog::control(Control::ConsoleLevel(level))?
    }
    if let (Some(state), Some(file)) = (state, value("file")) {
        return sequenced(Path::new(file), Path::new(state), value("input"));
    }
    let mut output = match value("file") {
        Some(f) if f == "-" => Output::File(Box::new(io::stdout())),
        Some(f) => Output::File(Box::new(
            OpenOptions::new().create(true).append(true).open(f)?,
        )),
        None => Output::Log(Path::new(bu_syslog::SOCKET)),
    };
    #[cfg(target_os = "linux")]
    if let Some(running) = running {
        return running.follow(&mut output);
    }
    let mut forward = |row: &[u8]| -> io::Result<()> {
        let record = dmesg::record::device(row).ok_or_else(|| bad("invalid kernel record"))?;
        if record.pri >= 192 {
            return Err(bad("invalid kernel priority"));
        }
        for line in record.text.split(|&c| c == b'\n') {
            let (seconds, rest) = (record.us / 1_000_000, record.us % 1_000_000);
            let mut text = format!("[{seconds:5}.{rest:06}] ").into_bytes();
            text.extend(line);
            output.send(&mut output.message(record.pri, &text))?
        }
        Ok(())
    };
    if value("input") == Some(OsStr::new("-")) {
        for row in io::stdin().lock().split(b'\n') {
            forward(&row?)?
        }
    } else {
        let mut dev = File::open("/dev/kmsg")?;
        let mut buf = [0; 8192];
        loop {
            let n = match dev.read(&mut buf) {
                Err(e) if e.kind() == io::ErrorKind::BrokenPipe => continue, // overwritten record
                r => r?,
            };
            if n == 0 {
                break;
            }
            if let Err(e) = forward(&buf[..n]) {
                if value("file").is_some() {
                    return Err(e);
                }
                bu_sys::eprintln!("klogd: {}", bu_diag::file_error(&e))
            }
        }
    }
    Ok(0)
}
/// Where the lines go.
enum Output<'a> {
    /// The socket of the system's log.
    Log(&'a Path),
    File(Box<dyn Write>),
}
impl Output<'_> {
    fn message(&self, priority: usize, text: &[u8]) -> Vec<u8> {
        let end: &[u8] = match self {
            Self::Log(_) => b"",
            Self::File(_) => b"\n",
        };
        let start = format!("<{priority}>kernel: ");
        [start.as_bytes(), text, end].concat()
    }
    /// After an error, `message` has what is still to go.
    fn send(&mut self, message: &mut Vec<u8>) -> io::Result<()> {
        match self {
            Self::Log(socket) => {
                bu_syslog::send(socket, message)?;
                message.clear();
            }
            Self::File(file) => {
                while !message.is_empty() {
                    match file.write(message) {
                        Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                        Ok(n) => drop(message.drain(..n)),
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => (),
                        Err(e) => return Err(e),
                    }
                }
            }
        }
        Ok(())
    }
}
/// Follow the kernel's sequenced snapshots into the bounded family at `file`,
/// or apply the one snapshot `input` names (`-` for standard input) and stop.
fn sequenced(file: &Path, state: &Path, input: Option<&OsStr>) -> io::Result<u8> {
    let boot = std::fs::read_to_string("/proc/sys/kernel/random/boot_id")?;
    let boot = boot.trim();
    if let Some(input) = input {
        let mut snapshot = Vec::new();
        if input == "-" {
            io::stdin().lock().read_to_end(&mut snapshot)?;
        } else {
            File::open(input)?.read_to_end(&mut snapshot)?;
        }
        cursor::Follower::restore(file, state, boot)?.apply(&snapshot)?;
        return Ok(0);
    }
    let source = Path::new(cursor::SOURCE);
    let mut snapshot = cursor::Snapshot::new();
    let mut follower = None;
    let mut failures = 0u64;
    loop {
        let result = (|| {
            if follower.is_none() {
                follower = Some(cursor::Follower::restore(file, state, boot)?);
            }
            follower.as_mut().unwrap().follow(&mut snapshot, source)
        })();
        match result {
            // A kernel without the snapshot file does not gain one later.
            Err(e) if e.kind() == io::ErrorKind::NotFound && !source.exists() => {
                return Err(io::Error::new(
                    e.kind(),
                    format!("{}: {}", cursor::SOURCE, bu_diag::file_error(&e)),
                ))
            }
            Err(e) => {
                // An append may have reached disk without its cursor: restore
                // the committed files and partial line before the next pass.
                follower = None;
                failures = failures.saturating_add(1);
                if failures == 1 {
                    bu_sys::eprintln!(
                        "klogd: kernel log unavailable; retrying: {}",
                        bu_diag::file_error(&e)
                    );
                }
            }
            Ok(()) if failures != 0 => {
                bu_sys::eprintln!("klogd: kernel log recovered after failed attempts={failures}");
                failures = 0;
            }
            Ok(()) => {}
        }
        // The kernel publishes no wakeup for new records; poll four times a second.
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
}
/// A console level is a decimal number from 1 through 8, with optional
/// leading zeros and plus sign, as klogd has always accepted.
fn console_level(v: &OsStr) -> Option<u8> {
    v.to_str()?
        .parse::<u8>()
        .ok()
        .filter(|n| (1..=8).contains(n))
}
fn detach(args: &[OsString]) -> io::Result<()> {
    use std::process::Stdio;
    let mut c = bu_sys::again("klogd")?;
    c.arg("-n")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    bu_sys::launch::new_session(&mut c, false);
    c.spawn().map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::console_level;
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    #[test]
    fn console_levels_are_the_decimal_numbers_1_through_8() {
        let level = |b: &[u8]| console_level(OsStr::from_bytes(b));
        // Leading zeros and a plus sign were always accepted.
        assert_eq!(level(b"1"), Some(1));
        assert_eq!(level(b"8"), Some(8));
        assert_eq!(level(b"0001"), Some(1));
        assert_eq!(level(b"+1"), Some(1));
        assert_eq!(level(b"+0008"), Some(8));
        for wrong in [
            &b"0"[..],
            b"9",
            b"256",
            b"-1",
            b"",
            b"+",
            b" 1",
            b"1 ",
            b"a\xff",
            b"1\xff",
        ] {
            assert_eq!(level(wrong), None, "{wrong:?}");
        }
    }
}
