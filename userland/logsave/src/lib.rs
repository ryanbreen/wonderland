//! Tee an input stream or a child process into a timestamped log.
#![forbid(unsafe_code)]
use bu_opt::Spec;
use bu_sys::{shell::Fork, OpenFlags};
use bu_time::{Timestamp, Zone};
use std::{
    ffi::{OsStr, OsString},
    fs::{File, OpenOptions},
    io::{self, Error, Read, Result, Write},
    os::{
        fd::AsFd,
        unix::{ffi::OsStrExt, fs::OpenOptionsExt, process::ExitStatusExt},
    },
    path::Path,
    process::{Command, ExitCode},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const HELP: &str = "Usage: logsave [-asv] LOG COMMAND [ARG ...]
Copy the command's output and errors to this terminal and LOG.
Use - as COMMAND to copy standard input.
  -a  append to LOG
  -s  omit bytes between control-A and control-B from LOG
  -v  include log headings on the terminal";

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    match run(&argv.skip(1).collect::<Vec<_>>()) {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            let _ = writeln!(io::stderr(), "logsave: {}", bu_diag::file_error(&e));
            ExitCode::FAILURE
        }
    }
}

/// Give the parts of the data that are not between control-A and control-B.
fn visible(hidden: &mut bool, data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for &byte in data {
        match byte {
            2 if *hidden => *hidden = false,
            _ if *hidden => {}
            1 => *hidden = true,
            _ => out.push(byte),
        }
    }
    out
}

/// Open the log. A link in its place could lead to any file, which would lose what
/// it holds, so that is `InvalidInput`. A named pipe that nobody reads is an error
/// like a missing folder, and not a wait.
fn open_log(path: &OsStr, append: bool) -> Result<File> {
    let file = OpenOptions::new()
        .create(true)
        .write(true)
        .append(append)
        .truncate(!append)
        .custom_flags((OpenFlags::NOFOLLOW | OpenFlags::NONBLOCK) as i32)
        .open(path)
        .map_err(|e| {
            if Path::new(path).is_symlink() {
                let what = "a symbolic link, which is not followed";
                return Error::new(io::ErrorKind::InvalidInput, what);
            }
            e
        })?;
    bu_sys::change_status(file.as_fd(), 0, OpenFlags::NONBLOCK as i32)?;
    Ok(file)
}

/// The log, or what is to go there once the file can be opened. A failure must not
/// cost the command, so the first one is kept for the end.
struct Log {
    file: Option<File>,
    pending: Vec<u8>,
    failure: Option<Error>,
}
impl Log {
    fn write(&mut self, data: &[u8]) {
        match &mut self.file {
            None => self.pending.extend_from_slice(data),
            Some(_) if self.failure.is_some() => {}
            Some(file) => self.failure = file.write_all(data).err(),
        }
    }
}

fn time(zone: &Zone) -> Result<String> {
    let sec = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(Error::other)?
        .as_secs();
    Timestamp::new(sec as i64, 0)
        .and_then(|ts| zone.format(ts, "%a %b %e %H:%M:%S %Y"))
        .map_err(|_| Error::other("cannot format time"))
}

fn run(args: &[OsString]) -> Result<u8> {
    let mut console = bu_sys::stdout();
    if args.first().is_some_and(|s| s == "--help") {
        writeln!(console, "{HELP}")?;
        return Ok(0);
    }
    if args.first().is_some_and(|s| s == "--version") {
        writeln!(
            console,
            "{}",
            bu_diag::version_line("logsave", env!("CARGO_PKG_VERSION"))
        )?;
        return Ok(0);
    }
    let opts = [
        Spec::short_only("a", 'a'),
        Spec::short_only("s", 's'),
        Spec::short_only("v", 'v'),
    ];
    let p = bu_opt::parse_native(&opts, args, true, |_| false)
        .map_err(|_| Error::other("invalid option"))?;
    let has = |name| p.options.iter().any(|o| o.name == name);
    let [path, program, tail @ ..] = p.operands.as_slice() else {
        return Err(Error::other("expected a log file and a command"));
    };
    // The log is the purpose. Neither it nor the command ends with the console's reader.
    bu_sys::outlive_reader()?;
    // A boot script can mount the destination as part of its work, or a later one
    // does. The log waits in memory until then.
    let mut log = Log {
        file: open_log(path, has("a")).ok(),
        pending: Vec::new(),
        failure: None,
    };
    let tz = Zone::load(std::env::var("TZ").ok().as_deref()).unwrap_or_else(|_| Zone::utc());
    let mut header = b"Log of ".to_vec();
    if *program == "-" {
        header.extend(b"stdin");
    } else {
        for word in p.operands[1..].iter() {
            header.extend(word.as_bytes());
            header.push(b' ');
        }
    }
    writeln!(header, "\n{}\n", time(&tz)?)?;
    log.write(&header);
    let mut shown = Ok(());
    let mut show = |data: &[u8]| {
        if shown.is_ok() {
            shown = console.write_all(data).and_then(|_| console.flush());
        }
    };
    if has("v") {
        show(&header);
    }
    let mut hidden = false;
    let mut copy = |stream: &mut dyn Read| -> Result<()> {
        let mut buf = [0; 8192];
        loop {
            let n = match stream.read(&mut buf) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                n => n?,
            };
            if n == 0 {
                return Ok(());
            }
            show(&buf[..n]);
            if has("s") {
                log.write(&visible(&mut hidden, &buf[..n]));
            } else {
                log.write(&buf[..n]);
            }
        }
    };
    let (status, note) = if *program == "-" {
        copy(&mut io::stdin().lock())?;
        (0, Vec::new())
    } else {
        // One shared pipe preserves the order of writes on both descriptors.
        let (mut reader, writer) = io::pipe()?;
        let name = program.as_bytes();
        let child = Command::new(program)
            .args(tail)
            .stdout(writer.try_clone()?)
            .stderr(writer)
            .spawn();
        match child {
            Ok(mut child) => {
                let result = copy(&mut reader);
                let status = child.wait()?;
                result?;
                match (status.code(), status.signal()) {
                    (Some(0), _) => (0, Vec::new()),
                    (Some(n), _) => (
                        n as u8,
                        [name, format!(" exited with status code {n}\n").as_bytes()].concat(),
                    ),
                    (None, n) => {
                        let n = n.unwrap_or(0);
                        // The original leaves out the blank before "died".
                        (
                            1,
                            [name, format!("died with signal {n}\n").as_bytes()].concat(),
                        )
                    }
                }
            }
            Err(e) => {
                let mut note = [name, b": "].concat();
                writeln!(note, "{}", bu_diag::file_error(&e))?;
                note.extend(name);
                note.extend(b" exited with status code 1\n");
                (1, note)
            }
        }
    };
    show(&note);
    log.write(&note);
    let footer = format!("\n{}\n----------------\n", time(&tz)?);
    log.write(footer.as_bytes());
    if has("v") {
        show(footer.as_bytes());
    }
    if log.file.is_none() {
        let pending = std::mem::take(&mut log.pending);
        match open_log(path, has("a")) {
            Ok(file) => {
                log.file = Some(file);
                log.write(&pending);
            }
            Err(e) if e.kind() == io::ErrorKind::InvalidInput => log.failure = Some(e),
            Err(_) => {
                if has("v") {
                    show(&[b"Backgrounding to save ", path.as_bytes(), b" later\n"].concat());
                }
                wait(path, has("a"), &pending)?;
            }
        }
    }
    let failed = |what: &OsStr, e: &Error| {
        let _ = writeln!(
            io::stderr(),
            "logsave: {}: {}",
            what.to_string_lossy(),
            bu_diag::file_error(e)
        );
    };
    if let Some(e) = &log.failure {
        failed(path, e);
    }
    if let Err(e) = &shown {
        failed(OsStr::new("standard output"), e);
    }
    Ok(status)
}

/// Leave a process that saves the log as soon as the file can be opened.
fn wait(path: &OsStr, append: bool, pending: &[u8]) -> Result<()> {
    if let Fork::Parent(_) = bu_sys::shell::fork()? {
        return Ok(());
    }
    let _ = bu_sys::process::setsid();
    if let Ok(null) = OpenOptions::new().read(true).write(true).open("/dev/null") {
        for stream in 0..3 {
            let _ = bu_sys::launch::redirect(&null, stream);
        }
    }
    // The caller's other files can hold a lock, or a pipe that somebody reads to its
    // end.
    let _ = bu_sys::accounts::session::close_from(3);
    loop {
        std::thread::sleep(Duration::from_secs(1));
        if let Ok(mut file) = open_log(path, append) {
            std::process::exit(i32::from(file.write_all(pending).is_err()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suppression_crosses_read_boundaries() {
        let mut hidden = false;
        let mut log = visible(&mut hidden, b"\xff\0\x01progress");
        log.extend(visible(&mut hidden, b"continues\x02\xfe\x01x\x01\x02!\x02"));
        assert_eq!(log, b"\xff\0\xfe!\x02");
    }
}
