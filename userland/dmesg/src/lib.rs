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
    } else {
        // A read can start in the middle of a record. Request one preceding byte
        // so a full buffer also reveals the first complete record boundary.
        let bytes = klog::snapshot(o.clear, o.size.map(|n| n + 1))?;
        let data = if o.size.is_some_and(|n| bytes.len() > n) {
            record::split_first(&bytes).1
        } else {
            &bytes
        };
        if o.raw && !o.json {
            return output::raw(&mut out, data, o.noescape);
        }
        for r in record::classic(data) {
            output.record(r)?;
        }
    }
    output.finish()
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
