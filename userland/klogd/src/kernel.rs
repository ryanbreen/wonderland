//! The kernel's messages on Linux.
//!
//! The kernel gives each line of /proc/kmsg to one reader and once only, so that what an
//! earlier run has forwarded does not come again. So a line that was read is kept until it
//! has gone out, and none is read while the log takes nothing.
use super::Output;
use bu_sys::signal::{sigaction, Sigaction, SIGINT, SIGQUIT, SIGTERM};
use std::{
    cell::Cell,
    fs::{self, File},
    io::{self, Read, Write},
    os::{
        fd::AsFd,
        unix::{
            fs::{OpenOptionsExt, PermissionsExt},
            net::UnixDatagram,
        },
    },
    time::Duration,
};

const SOURCE: &str = "/proc/kmsg";
const PID_FILE: &str = "/run/klogd.pid";

/// The open source. Its lock keeps a second program from taking half of the lines, also
/// where no process ID file can be written, and only root can open it to take that lock.
pub struct Running {
    source: File,
    has_pid_file: bool,
}
impl Running {
    pub fn claim() -> io::Result<Self> {
        let mut options = File::options();
        options
            .read(true)
            .custom_flags(bu_sys::OpenFlags::NONBLOCK as i32);
        let source = options.open(SOURCE).map_err(|e| {
            let reason = bu_diag::file_error(&e);
            io::Error::new(e.kind(), format!("{SOURCE}: {reason}"))
        })?;
        match bu_sys::lock_exclusive(source.as_fd()) {
            Ok(()) => Ok(Self {
                source,
                has_pid_file: false,
            }),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                Err(io::Error::new(e.kind(), "Already running."))
            }
            Err(e) => Err(e),
        }
    }

    /// Give each line with its priority to `output`, until a signal ends the program.
    pub fn follow(mut self, output: &mut Output) -> io::Result<u8> {
        const ENDS: [i32; 3] = [SIGTERM, SIGINT, SIGQUIT];
        for signal in ENDS {
            sigaction(signal, Some(&Sigaction::counted()), None)?;
        }
        // Without the file, the program still does its work.
        self.has_pid_file = write_pid().is_ok();
        let has_ended = || ENDS.iter().any(|&n| bu_sys::handlers::caught(n) != 0);
        forward(&mut self.source, output, has_ended)?;
        Ok(0)
    }
}
impl Drop for Running {
    fn drop(&mut self) {
        if self.has_pid_file {
            let _ = fs::remove_file(PID_FILE);
        }
    }
}

fn write_pid() -> io::Result<()> {
    let mut options = File::options();
    options.write(true).create(true).truncate(true).mode(0o644);
    options.custom_flags(bu_sys::OpenFlags::NOFOLLOW as i32);
    let mut file = options.open(PID_FILE)?;
    file.set_permissions(fs::Permissions::from_mode(0o644))?;
    writeln!(file, "{}", std::process::id())
}

fn forward(
    source: &mut (impl Read + AsFd),
    output: &mut Output,
    has_ended: impl Fn() -> bool,
) -> io::Result<()> {
    let mut bytes = [0; 8192];
    let mut part = Vec::new();
    let has_told = Cell::new(false);
    // Say once that the log takes nothing, and look again in a second.
    let wait = |e: &io::Error| {
        if !has_told.replace(true) {
            bu_sys::eprintln!("klogd: {}; waiting", bu_diag::file_error(e))
        }
        std::thread::sleep(Duration::from_secs(1));
    };
    while !has_ended() {
        // A signal ends the wait, or comes just before it and is seen after ten seconds.
        match bu_sys::terminal::poll_inputs(&[source.as_fd()], 10_000) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            ready => ready?,
        };
        if let Output::Log(socket) = output {
            if let Err(e) = UnixDatagram::unbound()?.connect(socket) {
                wait(&e);
                continue;
            }
        }
        match source.read(&mut bytes) {
            Ok(0) => break,
            Ok(n) => part.extend_from_slice(&bytes[..n]),
            Err(e) => match e.kind() {
                // Nothing yet, or the ring went on past this reader.
                io::ErrorKind::WouldBlock
                | io::ErrorKind::Interrupted
                | io::ErrorKind::BrokenPipe => continue,
                _ => return Err(e),
            },
        }
        while let Some(end) = part.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = part.drain(..=end).collect();
            let (priority, text) = split(&line[..end]);
            let mut message = output.message(priority, text);
            while let Err(e) = output.send(&mut message) {
                let is_full = matches!(
                    e.kind(),
                    io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded
                );
                if matches!(output, Output::File(_)) && !is_full {
                    return Err(e);
                }
                wait(&e);
                if has_ended() {
                    return Ok(());
                }
            }
            has_told.set(false);
        }
    }
    Ok(())
}

/// The priority before a line, or kern.info where it has none.
fn split(line: &[u8]) -> (usize, &[u8]) {
    let read = || {
        let rest = line.strip_prefix(b"<")?;
        let end = rest.iter().position(|&b| b == b'>')?;
        let number = std::str::from_utf8(&rest[..end]).ok()?.parse().ok()?;
        (number < 192).then_some((number, &rest[end + 1..]))
    };
    read().unwrap_or((6, line))
}

#[test]
fn a_line_has_its_priority_first() {
    assert_eq!(split(b"<4>[    1.5] a <b>"), (4, &b"[    1.5] a <b>"[..]));
    assert_eq!(split(b"<30>x"), (30, &b"x"[..]));
    assert_eq!(split(b"<192>x"), (6, &b"<192>x"[..]));
    assert_eq!(split(b"plain"), (6, &b"plain"[..]));
}

/// The kernel does not give a line again.
#[test]
fn lines_wait_for_the_log() {
    use std::os::unix::net::UnixStream;
    let name = format!("klogd-waits-{}", std::process::id());
    let socket = std::env::temp_dir().join(name);
    let (mut source, mut kernel) = UnixStream::pair().unwrap();
    kernel.write_all(b"<4>first\n<5>second\n").unwrap();
    let texts = std::thread::scope(|scope| {
        let forwarding = scope.spawn(|| forward(&mut source, &mut Output::Log(&socket), || false));
        std::thread::sleep(Duration::from_millis(300));
        let receive = |log: &UnixDatagram| {
            let mut text = [0; 64];
            let n = log.recv(&mut text).unwrap();
            String::from_utf8_lossy(&text[..n]).into_owned()
        };
        let log = UnixDatagram::bind(&socket).unwrap();
        let mut texts = vec![receive(&log), receive(&log)];
        // The log goes away for a while and comes back.
        drop(log);
        fs::remove_file(&socket).unwrap();
        kernel.write_all(b"<6>third\n").unwrap();
        std::thread::sleep(Duration::from_millis(300));
        let log = UnixDatagram::bind(&socket).unwrap();
        texts.push(receive(&log));
        drop(kernel);
        forwarding.join().unwrap().unwrap();
        fs::remove_file(&socket).unwrap();
        texts
    });
    let sent = ["<4>kernel: first", "<5>kernel: second", "<6>kernel: third"];
    assert_eq!(texts, sent);
}
