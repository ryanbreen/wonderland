//! dmesg(1) through syslog(2), or through the records of /dev/kmsg.
#![forbid(unsafe_code)]
mod options;
mod output;
pub mod record;

use bu_sys::klog;
use options::{Follow, Options};
use output::{Clock, Output};
use std::{
    ffi::{OsStr, OsString},
    fs::{self, OpenOptions},
    io::{self, IsTerminal, Read, Write},
    os::{
        fd::AsFd,
        unix::{ffi::OsStrExt, fs::OpenOptionsExt},
    },
    process::ExitCode,
};

type Result<T> = std::result::Result<T, OsString>;

fn error_value(prefix: &str, v: &OsStr, suffix: &str) -> OsString {
    let mut msg = OsString::from(prefix);
    msg.push(v);
    msg.push(suffix);
    msg
}

fn read_error(e: io::Error) -> OsString {
    if cfg!(target_os = "macos") && e.kind() == io::ErrorKind::Unsupported {
        return "not supported on macOS, where only /sbin/dmesg can read the kernel's log".into();
    }
    format!("read kernel buffer failed: {}", bu_diag::file_error(&e)).into()
}

/// Open the log's device at the record that the options ask for first.
fn device(o: &Options) -> io::Result<fs::File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(if o.follow == Follow::Off {
            bu_sys::OpenFlags::NONBLOCK as i32
        } else {
            0
        })
        .open("/dev/kmsg")?;
    klog::position(file.as_fd(), o.follow == Follow::New)?;
    Ok(file)
}

fn records(
    o: &Options,
    log: Option<fs::File>,
    clock: Clock,
    mut out: impl Write,
) -> io::Result<()> {
    if o.file.is_none() && log.is_none() {
        // A read can start in the middle of a record. Request one preceding byte
        // so a full buffer also reveals the first complete record boundary. Where
        // a line can lack a time, the one that it goes by can be anywhere before it.
        let size = o.size.filter(|_| !o.timeless);
        let bytes = klog::snapshot(o.clear, size.map(|n| n + 1))?;
        return buffer(o, &bytes, clock, out);
    }
    let mut output = Output::new(o, clock, &mut out);
    if let Some(path) = o.file {
        let data = fs::read(path)?;
        if o.device_file {
            for bytes in data.split(|&b| b == 0).filter(|s| !s.is_empty()) {
                output.record(parse_device(bytes)?)?;
            }
        } else if o.raw && !o.json {
            return output::raw(&mut out, &data, o.noescape);
        } else {
            for r in record::classic(&data) {
                output.record(r)?;
            }
        }
    } else if let Some(mut file) = log {
        // A /dev/kmsg record on Breenix: 1024 payload bytes, up to four bytes per escape,
        // plus space for the decimal priority, sequence, time, and flags.
        let mut buf = [0; 4 * 1024 + 64];
        loop {
            match file.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => output.record(parse_device(&buf[..n])?)?,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock && o.follow == Follow::Off => break,
                // The kernel advances the cursor past overwritten records on EPIPE.
                Err(e) if e.kind() == io::ErrorKind::BrokenPipe => continue,
                Err(e) => return Err(e),
            }
        }
    }
    output.finish()
}

/// Show the end of the kernel's buffer that the options ask for.
fn buffer(o: &Options, bytes: &[u8], clock: Clock, mut out: impl Write) -> io::Result<()> {
    let size = o.size.unwrap_or(bytes.len());
    let (before, data) = record::last_bytes(bytes, size);
    if o.raw && !o.json {
        return output::raw(&mut out, data, o.noescape);
    }
    let mut output = Output::new(o, clock, out);
    output.before = record::classic(before).filter(|r| r.timed).last().map(|r| r.us);
    for r in record::classic(data) {
        output.record(r)?;
    }
    output.finish()
}

#[test]
fn a_line_goes_by_a_time_before_the_bytes_shown() -> io::Result<()> {
    // The log of FreeBSD's kernel: the last message has 201 lines, and the first alone has the time.
    let first = "<6>[5.000000] old\n<6>[90.000000] report\n";
    let rest: String = (0..200).map(|n| format!("<6>line {n} of the report\n")).collect();
    let log = [first, &rest].concat();
    let shown = |option: &str| -> io::Result<String> {
        let args = ["-s4096", option].map(OsString::from);
        let mut o = Options::parse(&args, false).map_err(|_| io::ErrorKind::InvalidInput)?.unwrap();
        o.timeless = true;
        let limit = Some(60_000_000);
        let clock = Clock {
            zone: bu_time::Zone::utc(),
            boot: 0,
            since: limit.filter(|_| o.since.is_some()),
            until: limit.filter(|_| o.until.is_some()),
        };
        let mut out = Vec::new();
        buffer(&o, log.as_bytes(), clock, &mut out)?;
        Ok(String::from_utf8_lossy(&out).into_owned())
    };
    let all = shown("-x")?.replace("kern  :info  : ", "");
    assert!(all.starts_with("line ") && all.ends_with("line 199 of the report\n") && all.len() < 4096);
    assert_eq!(shown("--since=@60")?, all);
    assert_eq!(shown("--until=@60")?, "");
    Ok(())
}

fn parse_device(data: &[u8]) -> io::Result<record::Record<'_>> {
    record::device(data)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "invalid kmsg record"))
}

// The image's file viewer cannot take a stream. Page a finite -H
// snapshot on the controlling terminal, leaving redirected output alone.
fn page(data: &[u8]) -> io::Result<()> {
    use bu_screen::{Event, InputMode, Terminal};
    let mut tty = Terminal::open_in(InputMode::Prompt)?;
    let mut out = bu_sys::stdout();
    let mut remaining = tty.size().0.saturating_sub(1).max(1);
    for line in data.split_inclusive(|&c| c == b'\n') {
        if remaining == 0 {
            out.write_all(b"--More--")?;
            out.flush()?;
            let key = tty.wait(std::time::Duration::MAX)?;
            // CR and erase-to-end-of-line (console_codes(4)).
            out.write_all(b"\r\x1b[K")?;
            remaining = match key {
                Event::Key(b'q' | b'Q') | Event::Eof | Event::Signal(_) | Event::Suspend => break,
                Event::Key(b'\r' | b'\n') => 1,
                _ => tty.size().0.saturating_sub(1).max(1),
            };
        }
        out.write_all(line)?;
        remaining -= 1;
    }
    out.flush()
}

fn run(argv: impl Iterator<Item = OsString>) -> Result<()> {
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();
    let Some(mut o) = Options::parse(&args, io::stdout().is_terminal())? else {
        return Ok(());
    };
    if let Some(action) = o.control {
        return klog::control(action)
            .map_err(|e| {
                let what = match action {
                    klog::Control::Clear => "clear kernel buffer failed",
                    _ => "klogctl failed",
                };
                format!("{what}: {}", bu_diag::file_error(&e)).into()
            });
    }
    if cfg!(target_os = "freebsd") && o.file.is_none() {
        // The kernel does not say that there is a new line, and says when it wrote one only
        // where kern.msgbuf_show_timestamp is set, as FreeBSD's dmesg(8) describes.
        if o.follow != Follow::Off {
            return Err("cannot follow the log of FreeBSD's kernel".into());
        }
        if o.times {
            let log = klog::snapshot(false, None).map_err(read_error)?;
            if !record::classic(&log).any(|r| r.timed) {
                return Err("the log of FreeBSD's kernel has no times \
                            (sysctl kern.msgbuf_show_timestamp=1 adds them to new lines)".into());
            }
        }
        o.timeless = true;
    }
    // Without a device, or without one that this user may read, the log comes
    // from syslog(2), as in a container.
    let mut log = None;
    if o.file.is_none() && !o.syslog && !o.clear {
        log = device(&o).ok();
        if log.is_none() {
            o.classic()?;
        }
    }
    let clock = Clock::new(&o)?;
    if o.pager && io::stdin().is_terminal() {
        let mut data = Vec::new();
        records(&o, log, clock, &mut data).map_err(read_error)?;
        return page(&data).map_err(|e| format!("pager: {}", bu_diag::file_error(&e)).into());
    }
    bu_diag::stdout(|out| records(&o, log, clock, out)).map_err(|e| {
        if bu_diag::is_write_error(&e) {
            bu_diag::file_error(&e).into()
        } else if let Some(path) = o.file {
            error_value(
                "cannot open ",
                path.as_os_str(),
                &format!(": {}", bu_diag::file_error(&e)),
            )
        } else {
            read_error(e)
        }
    })
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    match run(argv) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            let mut stderr = io::stderr().lock();
            let _ = stderr
                .write_all(b"dmesg: ")
                .and_then(|_| stderr.write_all(e.as_bytes()))
                .and_then(|_| stderr.write_all(b"\n"));
            ExitCode::FAILURE
        }
    }
}
