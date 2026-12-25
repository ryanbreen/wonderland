//! ipmaddr(8): show and change an interface's multicast addresses.
//!
//! `show` reads the kernel's tables: /proc/net/dev_mcast for link-layer
//! groups, /proc/net/igmp for IPv4 groups, and /proc/net/igmp6 for IPv6
//! groups (proc(5)); a table the kernel lacks is skipped. `add` and `del`
//! send SIOCADDMULTI and SIOCDELMULTI (netdevice(7)) with a link-layer
//! address.
//!
//! The grammar, the output, and the diagnostics follow the reference as
//! observed (see the suite's README): its errors carry no program name, and
//! a usage mistake exits with status 3.
#![forbid(unsafe_code)]
use bu_netcfg::groups::{Groups, TABLES};
use std::{
    ffi::OsString,
    io::{self, Write},
    os::unix::ffi::OsStrExt,
    path::Path,
    process::ExitCode,
};

const NAME: &str = "ipmaddr";
const USAGE: &str = "Usage: ipmaddr [ add | del ] MULTIADDR dev STRING
       ipmaddr show [ dev STRING ] [ ipv4 | ipv6 | link | all ]
       ipmaddr -V | -version
";
const USAGE_STATUS: u8 = 3;
/// netdevice(7): an interface name holds at most 15 bytes and a NUL.
const IFNAMSIZ: usize = 16;
const SIOCADDMULTI: u32 = 0x8931;
const SIOCDELMULTI: u32 = 0x8932;

/// What ipmaddr asks of the system.
pub trait System {
    fn read(&self, path: &Path) -> io::Result<Vec<u8>>;
    /// Join (`add`) or leave a link-layer group on an interface.
    fn multicast(&mut self, add: bool, interface: &[u8], address: &[u8]) -> io::Result<()>;
}

pub struct Host;

impl System for Host {
    fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        std::fs::read(path)
    }
    fn multicast(&mut self, add: bool, interface: &[u8], address: &[u8]) -> io::Result<()> {
        let mut request = [0; bu_sys::netcfg::IFREQ];
        let length = interface.len().min(IFNAMSIZ - 1);
        request[..length].copy_from_slice(&interface[..length]);
        // The sockaddr at 16 has family 0 (AF_UNSPEC) and 14 bytes of data.
        let length = address.len().min(14);
        request[18..18 + length].copy_from_slice(&address[..length]);
        bu_sys::netcfg::interface(if add { SIOCADDMULTI } else { SIOCDELMULTI }, &mut request)
    }
}

/// `word` is a prefix of `whole`, as the reference matches its keywords.
fn matches(word: &[u8], whole: &str) -> bool {
    whole.as_bytes().starts_with(word)
}

/// A link-layer address as the reference reads one: pairs of hexadecimal
/// digits, colons anywhere skipped. A pair's first character must be a
/// digit; a lone digit at the end is a mistake.
fn parse_address(text: &[u8]) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut at = 0;
    while at < text.len() {
        if text[at] == b':' {
            at += 1;
            continue;
        }
        let high = (text[at] as char).to_digit(16)?;
        let low = (*text.get(at + 1)? as char).to_digit(16);
        bytes.push(match low {
            Some(low) => (high * 16 + low) as u8,
            None => high as u8,
        });
        at += 2;
    }
    Some(bytes)
}

/// Whether the system has any of the tables asked for, or a usage mistake.
fn show(words: &[OsString], system: &dyn System, out: &mut dyn Write) -> Result<bool, ()> {
    let (mut family, mut device) = (None, None::<Vec<u8>>);
    let mut words = words.iter().map(|w| w.as_bytes());
    while let Some(word) = words.next() {
        let name = match word {
            b"dev" => words.next().ok_or(())?,
            b"ipv4" => {
                family = Some("inet");
                continue;
            }
            b"ipv6" => {
                family = Some("inet6");
                continue;
            }
            b"link" => {
                family = Some("link");
                continue;
            }
            b"all" => {
                family = None;
                continue;
            }
            other => other,
        };
        if name.len() >= IFNAMSIZ {
            return Err(());
        }
        device = Some(name.to_vec());
    }
    let mut groups = Groups::new();
    let mut known = false;
    for (kind, file, parse) in TABLES {
        if family.is_none_or(|f| f == kind) {
            if let Ok(text) = system.read(&Path::new("/proc/net").join(file)) {
                known = true;
                parse(&text, &mut groups);
            }
        }
    }
    // A kernel without IPv6 or multicast lacks a table. macOS and FreeBSD lack all.
    if !known && cfg!(any(target_os = "macos", target_os = "freebsd")) {
        return Ok(false);
    }
    for ((index, name), entries) in groups {
        if device.as_ref().is_some_and(|d| *d != name) {
            continue;
        }
        let _ = write!(out, "{index}:\t");
        let _ = out.write_all(&name);
        let _ = out.write_all(b"\n");
        for g in entries {
            let _ = write!(out, "\t{:<6}{}", g.family, g.address);
            if g.users > 1 {
                let _ = write!(out, " users {}", g.users);
            }
            let _ = writeln!(out, "{}", if g.fixed { " static" } else { "" });
        }
    }
    Ok(true)
}

pub fn run(args: &[OsString], system: &mut dyn System, out: &mut dyn Write, err: &mut dyn Write) -> u8 {
    let usage = |err: &mut dyn Write| {
        let _ = err.write_all(USAGE.as_bytes());
        USAGE_STATUS
    };
    let unknown = |err: &mut dyn Write| {
        let _ = writeln!(err, "{NAME}: the multicast addresses cannot be read on this system");
        1
    };
    let mut args = args;
    while let Some(option) = args.first().map(|a| a.as_bytes()).filter(|a| a.len() > 1 && a[0] == b'-') {
        if matches(option, "-V") || matches(option, "--version") {
            let _ = writeln!(out, "{}", bu_diag::version_line(NAME, env!("CARGO_PKG_VERSION")));
            return 0;
        }
        if matches(option, "-h") || matches(option, "--help") {
            let _ = out.write_all(USAGE.as_bytes());
            return 0;
        }
        // -stats: the reference takes it and shows nothing more.
        if !matches(option, "-stats") {
            return usage(err);
        }
        args = &args[1..];
    }
    let Some((command, rest)) = args.split_first() else {
        return match show(&[], system, out) {
            Ok(false) => unknown(err),
            _ => 0,
        };
    };
    let command = command.as_bytes();
    let add = matches(command, "add");
    if add || matches(command, "delete") {
        let [address, dev, interface] = rest else { return usage(err) };
        if dev.as_bytes() != b"dev" {
            return usage(err);
        }
        let Some(address) = parse_address(address.as_bytes()) else { return usage(err) };
        return match system.multicast(add, interface.as_bytes(), &address) {
            Ok(()) => 0,
            Err(e) => {
                let _ = writeln!(err, "ioctl: {}", bu_diag::file_error(&e));
                1
            }
        };
    }
    if matches(command, "show") || matches(command, "lst") || matches(command, "list") {
        return match show(rest, system, out) {
            Ok(true) => 0,
            Ok(false) => unknown(err),
            Err(()) => usage(err),
        };
    }
    usage(err)
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();
    let status = run(&args, &mut Host, &mut bu_sys::stdout(), &mut bu_sys::messages().lock());
    if bu_sys::stdout().flush().is_err() {
        return ExitCode::FAILURE;
    }
    status.into()
}

#[cfg(test)]
mod tests;
