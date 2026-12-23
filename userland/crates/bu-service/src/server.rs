//! What the network servers share: how they read numbers, addresses, and
//! users, and how they leave the terminal. Each error is the message that
//! follows the command's name.
use crate::account::{self, Identity};
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, Read, Write},
    net::{Ipv4Addr, Shutdown, SocketAddr, TcpStream},
    ops::RangeInclusive,
    os::unix::{ffi::OsStrExt, process::CommandExt},
    process::{Command, ExitCode, Stdio},
    time::{Duration, Instant},
};

pub fn number(text: &OsStr, range: RangeInclusive<u64>) -> Result<u64, String> {
    let shown = text.display();
    let n = crate::number(text)
        .filter(|_| !text.is_empty())
        .ok_or_else(|| format!("invalid number '{shown}'"))?;
    if !range.contains(&n) {
        let (low, high) = range.into_inner();
        return Err(format!("number {shown} is not in {low}..{high} range"));
    }
    Ok(n)
}

/// A host name or address, where 0 is every local IPv4 address.
pub fn address(host: &OsStr, port: u16) -> Result<SocketAddr, String> {
    if host == "0" {
        return Ok((Ipv4Addr::UNSPECIFIED, port).into());
    }
    let bytes = host.as_bytes();
    // Brackets set an IPv6 address apart from its port.
    let bare = bytes
        .strip_prefix(b"[")
        .and_then(|rest| rest.strip_suffix(b"]"))
        .unwrap_or(bytes);
    bu_inet::endpoints(bare, port)
        .ok()
        .and_then(|found| found.first().copied())
        .ok_or_else(|| format!("bad address '{}'", host.display()))
}

/// `[HOST:]PORT`.
pub fn address_and_port(text: &OsStr, protocol: &[u8]) -> Result<SocketAddr, String> {
    let bytes = text.as_bytes();
    let (host, port) = match bytes.iter().rposition(|&b| b == b':') {
        Some(at) => (&bytes[..at], &bytes[at + 1..]),
        None => (b"0".as_slice(), bytes),
    };
    let port = bu_inet::service(port, protocol)
        .map_err(|_| format!("bad address '{}'", text.display()))?;
    address(OsStr::from_bytes(host), port)
}

pub fn identity(spec: &OsStr) -> Result<Identity, String> {
    account::server(spec.as_bytes())
        .ok()
        .flatten()
        .ok_or_else(|| format!("unknown user/group {}", spec.display()))
}

/// Why a server can't have its address.
pub fn bound(error: io::Error) -> String {
    format!("bind: {}", bu_inet::reason(&error))
}

/// End a connection after the reply. To close it while input is left would
/// reset it, and the client could lose the end of the reply, so this waits a
/// little for the client to close its side.
pub fn close(mut stream: &TcpStream) {
    let _ = stream.shutdown(Shutdown::Write);
    let until = Instant::now() + Duration::from_secs(2);
    loop {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() || stream.set_read_timeout(Some(left)).is_err() {
            break;
        }
        if !matches!(stream.read(&mut [0; 4096]), Ok(n) if n != 0) {
            break;
        }
    }
    let _ = stream.shutdown(Shutdown::Both);
}

/// The hidden first argument of a server's detached process.
const DETACHED: &str = "--detached";

/// Whether this is the detached process, and the arguments the user gave.
pub fn arguments(args: &[OsString]) -> (bool, &[OsString]) {
    match args.split_first() {
        Some((first, rest)) if first == DETACHED => (true, rest),
        _ => (false, args),
    }
}

/// Start the server again in a session of its own, and wait until it is ready
/// or has said why it can't be.
pub fn detach(name: &str, args: &[OsString]) -> io::Result<ExitCode> {
    let mut cmd = Command::new(std::env::current_exe()?);
    cmd.arg0(name)
        .arg(DETACHED)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped());
    bu_sys::launch::new_session(&mut cmd, false);
    let mut child = cmd.spawn()?;
    let mut word = Vec::new();
    if let Some(mut out) = child.stdout.take() {
        out.read_to_end(&mut word)?;
    }
    Ok(match word.is_empty() {
        false => ExitCode::SUCCESS,
        true => ExitCode::FAILURE,
    })
}

/// Tell the process that waits in `detach` to go, and let go of its terminal.
pub fn ready() -> io::Result<()> {
    io::stdout().write_all(b"\n")?;
    io::stdout().flush()?;
    let null = File::options().write(true).open("/dev/null")?;
    bu_sys::launch::redirect(&null, 1)?;
    bu_sys::launch::redirect(&null, 2)
}
