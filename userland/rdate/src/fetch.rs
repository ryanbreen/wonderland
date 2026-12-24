//! The addresses of the server, and its time by RFC 868.
use std::{
    ffi::OsStr,
    io::{self, Read},
    net::SocketAddr,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub(crate) const NS: i128 = 1_000_000_000;
/// Every wait for an RFC 868 server ends after this.
const WAIT: Duration = Duration::from_secs(5);
/// A wait that ended, which each system words in its own way.
pub(crate) const LATE: &str = "Connection timed out";

pub(crate) fn trouble(e: &io::Error) -> String {
    match e.kind() {
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => LATE.into(),
        _ => bu_inet::reason(e),
    }
}

/// The local clock, in nanoseconds since 1970.
pub(crate) fn wall() -> i128 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(time) => time.as_nanos() as i128,
        Err(before) => -(before.duration().as_nanos() as i128),
    }
}

/// Seconds since 1900 as seconds since 1970. The count wraps in 2036, so a
/// time from before 1970 is one from after that.
pub(crate) fn era(seconds: u32) -> i64 {
    const EPOCH: i64 = 2_208_988_800;
    let since = i64::from(seconds) - EPOCH;
    if since < 0 {
        since + (1 << 32)
    } else {
        since
    }
}

/// The addresses of the host, of IPv6 or IPv4 alone when `six` names one.
pub(crate) fn addresses(
    host: &OsStr,
    port: u16,
    six: Option<bool>,
) -> Result<Vec<SocketAddr>, String> {
    let bytes = host.as_encoded_bytes();
    let fail = |reason: &str| format!("{}: {reason}", host.to_string_lossy());
    // getaddrinfo(3) also takes the short and the hexadecimal forms of IPv4.
    let numeric = bu_inet::numeric(bytes, port)
        .or_else(|| bu_inet::inet_aton(bytes).map(|ip| (ip, port).into()));
    let mut list = match numeric {
        Some(address) => vec![address],
        None => bu_inet::endpoints(bytes, port).map_err(|e| {
            let text = bu_diag::file_error(&e);
            let again = text.contains("Try again") || text.contains("Temporary failure");
            fail(if again {
                "Temporary failure in name resolution"
            } else {
                "Name or service not known"
            })
        })?,
    };
    if let Some(six) = six {
        list.retain(|address| address.is_ipv6() == six);
    }
    if list.is_empty() {
        return Err(fail(if numeric.is_some() {
            "Address family for hostname not supported"
        } else {
            "No address associated with hostname"
        }));
    }
    Ok(list)
}

/// The server's time in seconds since 1970.
pub(crate) fn seconds(addresses: &[SocketAddr], datagram: bool) -> Result<i64, String> {
    let connect = |e: io::Error| format!("Could not connect socket: {}", trouble(&e));
    let read = |e: io::Error| match e.kind() {
        io::ErrorKind::UnexpectedEof => "Could not read data: the reply is too short".to_string(),
        _ => format!("Could not read data: {}", trouble(&e)),
    };
    let mut bytes = [0; 4];
    if !datagram {
        bu_inet::try_addresses(addresses, |a| bu_inet::connect(a, Some(WAIT)))
            .map_err(connect)?
            .read_exact(&mut bytes)
            .map_err(read)?;
        return Ok(era(u32::from_be_bytes(bytes)));
    }
    let mut last = String::new();
    for &address in addresses {
        let opened = bu_inet::udp(address, Some(WAIT)).and_then(|socket| {
            socket.connect(address)?;
            Ok(socket)
        });
        // An empty datagram asks for the time.
        last = match opened {
            Err(e) => connect(e),
            Ok(socket) => match socket.send(&[]).and_then(|_| socket.recv(&mut bytes)) {
                Ok(4) => return Ok(era(u32::from_be_bytes(bytes))),
                Ok(_) => read(io::ErrorKind::UnexpectedEof.into()),
                Err(e) => read(e),
            },
        };
    }
    Err(last)
}
