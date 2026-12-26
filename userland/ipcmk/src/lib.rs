//! ipcmk(1): make System V and POSIX objects for communication between
//! processes. The messages are util-linux 2.41.5's, observed as a black box.
#![forbid(unsafe_code)]
use bu_intarg::{Bad, RANGE_TEXT};
use bu_opt::{Arg::*, Spec};
use bu_sys::{
    posix_ipc::{self, Named},
    sysinfo::{ipc_create, Ipc},
};
use std::{
    ffi::{OsStr, OsString},
    io,
    os::unix::ffi::OsStrExt,
    process::ExitCode,
};

const NAME: &str = "ipcmk";
const HELP: &str = "Usage: ipcmk [OPTION]...
Make objects that processes use to communicate, and print their identifiers.
They stay after this command ends. Remove them with ipcrm.

  -M, --shmem SIZE        a shared memory segment
  -Q, --queue             a message queue
  -S, --semaphore COUNT   a set of semaphores
  -m, --posix-shmem SIZE  POSIX shared memory
  -q, --posix-mqueue      a POSIX message queue
  -s, --posix-semaphore   a POSIX semaphore
  -n, --name NAME         the name of the POSIX objects
  -p, --mode MODE         the permissions in octal (0644)
  -h, --help              show this help and exit
  -V, --version           show the version and exit

SIZE takes a suffix: K, M, G, and so on, or KiB, are powers of 1024, and KB of
1000. The name of a message queue starts with a slash.
";

const OPTIONS: &[Spec] = &[
    Spec::new("shmem", Some('M'), Required),
    Spec::new("posix-shmem", Some('m'), Required),
    Spec::new("semaphore", Some('S'), Required),
    Spec::new("posix-semaphore", Some('s'), Flag),
    Spec::new("queue", Some('Q'), Flag),
    Spec::new("posix-mqueue", Some('q'), Flag),
    Spec::new("mode", Some('p'), Required),
    Spec::new("name", Some('n'), Required),
    Spec::new("help", Some('h'), Flag),
    Spec::new("version", Some('V'), Flag),
];

fn size(value: &OsStr) -> Result<u64, String> {
    bu_intarg::size(value).map_err(|bad| {
        let reason = if bad == Bad::Range { RANGE_TEXT } else { "Invalid argument" };
        format!("failed to parse size: '{}': {reason}", value.to_string_lossy())
    })
}

/// strtoul(3) in base 8, so spaces and a sign may come first.
fn mode(value: &OsStr) -> Result<u32, String> {
    let text = value.to_str().unwrap_or("").trim_start_matches(|c: char| c.is_ascii_whitespace() || c == '\x0b');
    let (negative, digits) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    // The original has no reason for what is not a number, and says "Success".
    if digits.is_empty() || !digits.bytes().all(|b| matches!(b, b'0'..=b'7')) {
        return Err("failed to parse mode: Success".into());
    }
    let number = u64::from_str_radix(digits, 8).map_err(|_| format!("failed to parse mode: {RANGE_TEXT}"))?;
    Ok(if negative { number.wrapping_neg() } else { number } as u32)
}

/// Make an object with a key of its own, so that ipcrm and other programs can
/// name it by that.
fn system_v(kind: Ipc, size: u64, mode: u32) -> io::Result<i32> {
    loop {
        let mut key = [0; 4];
        bu_sys::random_bytes(&mut key)?;
        // 0 is IPC_PRIVATE, which is no key.
        let key = i32::from_ne_bytes(key);
        if key == 0 {
            continue;
        }
        match ipc_create(kind, key.into(), size, mode) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            result => return result,
        }
    }
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();
    let diag = bu_diag::Diagnostics(NAME);
    let mut out = bu_diag::Reports::default();
    let (parsed, end) = bu_opt::getopt_partial(OPTIONS, &args);
    let mut permissions = 0o644;
    let mut name = None;
    // In the order in which the original makes them, whatever the options' is.
    let (mut segment, mut memory, mut queue, mut mqueue, mut set, mut semaphore) = (None, None, false, false, None, false);
    for option in &parsed.options {
        let value = option.value.unwrap_or_default();
        let number = match option.name {
            "help" => return diag.help(HELP, 0),
            "version" => return diag.version(env!("CARGO_PKG_VERSION"), 0),
            "shmem" => size(value).map(|n| segment = Some(n)),
            "posix-shmem" => size(value).map(|n| memory = Some(n)),
            "semaphore" => bu_intarg::int32(value)
                .map(|n| set = Some(n))
                .map_err(|bad| bu_intarg::message("failed to parse elements", value, bad)),
            "mode" => mode(value).map(|n| permissions = n),
            other => {
                match other {
                    "queue" => queue = true,
                    "posix-mqueue" => mqueue = true,
                    "posix-semaphore" => semaphore = true,
                    _ => name = Some(value.as_bytes()),
                }
                Ok(())
            }
        };
        if let Err(reason) = number {
            return diag.error(reason.as_str(), 1);
        }
    }
    if let Err(reason) = end {
        return diag.usage_os(&reason, 1);
    }
    if segment.is_none() && memory.is_none() && set.is_none() && !(queue || mqueue || semaphore) {
        return diag.usage("bad usage", 1);
    }
    if name.is_none() && (memory.is_some() || mqueue || semaphore) {
        return diag.usage("name is required for POSIX IPC", 1);
    }

    let numbered = |kind, size, what: &str, title: &str, out: &mut bu_diag::Reports| match system_v(kind, size, permissions) {
        Ok(id) => {
            out.line(format_args!("{title} id: {id}"));
            Ok(())
        }
        Err(e) => Err((what.to_string(), e)),
    };
    let named = |kind, size, what: &str, out: &mut bu_diag::Reports| {
        let name = name.unwrap_or_default();
        posix_ipc::create(kind, name, size, permissions).map_err(|e| (format!("POSIX {what}"), e))?;
        out.bytes(&[format!("POSIX {what} name: ").as_bytes(), name, b"\n"]);
        Ok(())
    };
    let make = |out: &mut bu_diag::Reports| {
        if let Some(size) = segment {
            numbered(Ipc::Memory, size, "share memory", "Shared memory", out)?;
        }
        if let Some(size) = memory {
            named(Named::Memory, size, "shared memory", out)?;
        }
        if queue {
            numbered(Ipc::Queue, 0, "message queue", "Message queue", out)?;
        }
        if mqueue {
            named(Named::Queue, 0, "message queue", out)?;
        }
        if let Some(count) = set {
            let count = u64::try_from(count).unwrap_or(0);
            numbered(Ipc::Semaphore, count, "semaphore", "Semaphore", out)?;
        }
        if semaphore {
            named(Named::Semaphore, 0, "semaphore", out)?;
        }
        Ok(())
    };
    match make(&mut out) {
        Ok(()) => out.finish(&diag, ExitCode::SUCCESS),
        Err((what, e)) => {
            let reason = format!("create {what} failed: {}", bu_diag::file_error(&e));
            out.finish(&diag, diag.error(reason.as_str(), 1))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mode_is_an_octal_number_of_any_size() {
        let read = |text: &str| mode(OsStr::new(text));
        assert_eq!(read("0600"), Ok(0o600));
        assert_eq!(read(" +77777"), Ok(0o77777));
        assert_eq!(read("-1"), Ok(u32::MAX));
        for bad in ["", "8", "64x", "99999999999999999999999"] {
            assert_eq!(read(bad), Err("failed to parse mode: Success".into()), "{bad}");
        }
        assert_eq!(read(&"7".repeat(27)), Err("failed to parse mode: Numerical result out of range".into()));
    }
}
