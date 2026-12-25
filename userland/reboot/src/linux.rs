//! What a machine with Linux does: shutdown(8) first, and reboot(2) at the end.
use crate::Plan;
use bu_sys::{
    netcfg,
    power::{self, Stop},
};
use bu_utmp as db;
use std::{
    ffi::{CString, OsString},
    fs::{self, OpenOptions},
    io,
    os::unix::fs::OpenOptionsExt,
    process::ExitCode,
};

/// The run level: what init says to its own commands, or what it has recorded.
fn level() -> Option<u8> {
    let first = |word: OsString| word.as_encoded_bytes().first().copied();
    if std::env::var_os("INIT_VERSION").is_some() {
        if let Some(level) = std::env::var_os("RUNLEVEL").and_then(first) {
            return Some(level);
        }
    }
    db::current(None)
        .ok()
        .and_then(|records| records.into_iter().find(|r| r.kind == db::RUN_LEVEL))
        .map(|r| r.pid as u8)
        .or_else(|| fs::read("/var/run/runlevel").ok()?.first().copied())
}

/// The words that shutdown(8) gets for this command.
fn words(action: &str) -> &'static [&'static str] {
    match action {
        "halt" => &["shutdown", "-h", "-H", "now"],
        "poweroff" => &["shutdown", "-h", "-P", "now"],
        _ => &["shutdown", "-r", "now"],
    }
}

pub fn stop(name: &str, plan: &Plan) -> ExitCode {
    if !plan.force {
        let level = level();
        if level.is_none() {
            bu_sys::eprintln!(
                "WARNING: could not determine runlevel - doing soft {name}\n  \
                 (it's better to use shutdown instead of {name} from the command line)"
            );
        }
        // In the levels 0 and 6, this is the last command that init runs.
        if !matches!(level, Some(b'0' | b'6')) {
            return shutdown::main(words(plan.action).iter().map(OsString::from));
        }
    }
    bu_sys::finish(name, Err(now(plan)))
}

/// Stop the machine. This returns only when that fails.
fn now(plan: &Plan) -> io::Error {
    let how = match (plan.action, &plan.message) {
        ("halt", _) => Stop::Halt,
        ("poweroff", _) => Stop::PowerOff,
        (_, Some(text)) => match CString::new(&text[..]) {
            // The kernel would cut a longer text.
            Ok(text) if text.count_bytes() < 256 => {
                return at_last(plan, |_| power::stop(Stop::Tell(&text)))
            }
            _ => return io::Error::other("the text for -m is longer than 255 bytes"),
        },
        _ => Stop::Restart,
    };
    at_last(plan, |plan| {
        if plan.kexec && matches!(how, Stop::Restart) {
            // Without a loaded kernel, this is a plain restart.
            let _ = power::stop(Stop::Kexec);
        }
        power::stop(how)
    })
}

/// Do what comes before the end, and then end it. Nothing of this may keep the machine
/// from stopping, for by now there is nobody to help. But where the kernel would refuse
/// the end, as in many containers, nothing of it is done.
fn at_last(plan: &Plan, end: impl FnOnce(&Plan) -> io::Error) -> io::Error {
    if let Err(refusal) = power::allowed() {
        return refusal;
    }
    if plan.record {
        let _ = bu_initctl::records().shutdown();
    }
    if plan.sync {
        bu_sys::sync_storage();
    }
    if plan.interfaces {
        interfaces_down();
    }
    if plan.standby && plan.action != "reboot" {
        disks_down();
    }
    end(plan)
}

/// Every interface with an IPv4 address, but for the loopback.
fn interfaces_down() {
    const GET_FLAGS: u32 = 0x8913;
    const SET_FLAGS: u32 = 0x8914;
    const UP: u16 = 1;
    for name in netcfg::addressed().unwrap_or_default() {
        if name.starts_with(b"lo\0") {
            continue;
        }
        let mut request = [0; netcfg::IFREQ];
        request[..name.len()].copy_from_slice(&name);
        if netcfg::interface(GET_FLAGS, &mut request).is_ok() {
            let flags = u16::from_ne_bytes([request[16], request[17]]) & !UP;
            request[16..18].copy_from_slice(&flags.to_ne_bytes());
            let _ = netcfg::interface(SET_FLAGS, &mut request);
        }
    }
}

/// Every fixed ATA disk.
fn disks_down() {
    for disk in fs::read_dir("/sys/block").into_iter().flatten().flatten() {
        let name = disk.file_name();
        if !matches!(name.as_encoded_bytes(), [b's' | b'h', b'd', ..])
            || !fs::read(disk.path().join("removable")).is_ok_and(|b| b.starts_with(b"0"))
        {
            continue;
        }
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(bu_sys::OpenFlags::NONBLOCK as i32)
            .open(std::path::Path::new("/dev").join(name));
        if let Ok(file) = file {
            let _ = power::standby(&file);
        }
    }
}
