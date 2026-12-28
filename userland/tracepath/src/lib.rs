//! tracepath(8) of iputils: the path MTU and the hops to a host, found with UDP
//! datagrams and without privileges.
#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_inet::Family;
use bu_opt::Spec;
use std::{
    ffi::{OsStr, OsString},
    io::{self, Write},
    net::{IpAddr, SocketAddr, UdpSocket},
    os::unix::ffi::OsStrExt,
    process::ExitCode,
    time::Duration,
};
mod network;
#[cfg(test)]
mod tests;
mod trace;

const DIAG: Diagnostics = Diagnostics("tracepath");
const HELP: &str = "\
Usage: tracepath [OPTION]... HOST[/PORT]
List the hops to HOST, and find the largest packet that the path takes whole.

  -4             use IPv4 only
  -6             use IPv6 only
  -b             show both the name and the address of each hop
  -l LENGTH      start with packets of LENGTH bytes, instead of 65535 for IPv4
                 or 128000 for IPv6
  -m HOPS        go no further than HOPS hops, instead of 30
  -n             show addresses, and look up no names
  -p PORT        start with this destination port, instead of 44444
  -h, --help     show this help
  -V, --version  show the version
";
const OPTIONS: &[Spec] = &[
    Spec::short_only("4", '4'),
    Spec::short_only("6", '6'),
    Spec::short_only("n", 'n'),
    Spec::short_only("b", 'b'),
    Spec::short_value("l", 'l'),
    Spec::short_value("m", 'm'),
    Spec::short_value("p", 'p'),
    Spec::new("help", Some('h'), bu_opt::Arg::Flag),
    Spec::new("version", Some('V'), bu_opt::Arg::Flag),
];
/// The exit status of a wrong use.
const USAGE: u8 = 255;
/// The destination port of the first probe.
const PORT: u16 = 44444;
/// How long to wait for a name server.
const NAME_WAIT: Duration = Duration::from_secs(5);

/// How to show a hop.
#[derive(Clone, Copy, Default)]
struct Names {
    numeric: bool,
    both: bool,
}
impl Names {
    /// `name` fails when it cannot be known whether the address has a name.
    fn show(self, from: IpAddr, name: impl Fn(IpAddr) -> io::Result<Option<Vec<u8>>>) -> Vec<u8> {
        let address = from.to_string().into_bytes();
        if self.numeric && !self.both {
            return address;
        }
        let name = match name(from) {
            Ok(name) => name.unwrap_or_else(|| address.clone()),
            Err(_) => b"???".to_vec(),
        };
        match self {
            Self { both: false, .. } => name,
            Self { numeric: true, .. } => [&address, &b" ("[..], &name, b")"].concat(),
            Self { .. } => [&name, &b" ("[..], &address, b")"].concat(),
        }
    }
}

enum Stop {
    /// The status and the reason.
    Failed(u8, OsString),
    /// The reason, if there is more to say than how to use the command.
    Usage(Option<OsString>),
}
impl Stop {
    fn new(reason: impl Into<OsString>) -> Self {
        Self::Failed(bu_diag::FAILURE, reason.into())
    }
    fn of(what: &OsStr, reason: &str) -> Self {
        let mut text = what.to_os_string();
        text.push(": ");
        text.push(reason);
        Self::new(text)
    }
}
impl From<io::Error> for Stop {
    fn from(error: io::Error) -> Self {
        Self::new(bu_diag::file_error(&error))
    }
}

/// A decimal number, as strtol(3) reads it, from 0 to `most`.
fn number(text: &OsStr, most: u32) -> Result<u32, Stop> {
    let invalid = |why: &str| {
        let mut reason = OsString::from("invalid argument: '");
        reason.push(text);
        reason.push("'");
        reason.push(why);
        Stop::new(reason)
    };
    let digits = text.as_bytes().trim_ascii_start();
    let digits = digits.strip_prefix(b"+").unwrap_or(digits);
    let unsigned = digits.strip_prefix(b"-").unwrap_or(digits);
    if unsigned.is_empty() || !unsigned.iter().all(u8::is_ascii_digit) {
        return Err(invalid(""));
    }
    // Only a number that is too large is left to fail.
    match std::str::from_utf8(digits).unwrap_or("").parse::<i64>() {
        Ok(value) => u32::try_from(value)
            .ok()
            .filter(|value| *value <= most)
            .ok_or_else(|| invalid(&format!(": out of range: 0 <= value <= {most}"))),
        Err(_) => Err(invalid(": Numerical result out of range")),
    }
}

/// The address of a host: the first that this system has a way to.
fn resolve(host: &OsStr, six: Option<bool>) -> Result<SocketAddr, Stop> {
    let addresses = match bu_inet::inet_aton(host.as_bytes()) {
        Some(ip) => vec![SocketAddr::new(ip.into(), 0)],
        None if host.is_empty() || host.as_bytes().iter().any(|b| b"'\"/ ".contains(b)) => {
            return Err(Stop::of(host, "Name or service not known"))
        }
        None => {
            let family = match six {
                Some(true) => Family::V6,
                Some(false) => Family::V4,
                None => Family::Any,
            };
            let found = bu_inet::endpoints_of(host.as_bytes(), 0, family);
            found.map_err(|error| Stop::of(host, bu_inet::lookup_reason(&error)))?
        }
    };
    let mut wanted: Vec<_> = addresses
        .into_iter()
        .filter(|address| six.is_none_or(|six| address.is_ipv6() == six))
        .collect();
    // RFC 6724: an address that can be reached, and IPv6 before IPv4.
    wanted.sort_by_key(|address| (!reachable(*address), address.is_ipv4()));
    wanted
        .first()
        .copied()
        .ok_or_else(|| Stop::of(host, "Address family for hostname not supported"))
}

/// Whether there is a route. Connecting a UDP socket sends nothing.
fn reachable(address: SocketAddr) -> bool {
    // The port is discard's. Port 0 is not a destination that macOS takes.
    bu_inet::udp(address, None)
        .and_then(|socket| socket.connect(SocketAddr::new(address.ip(), 9)))
        .is_ok()
}

fn run(args: &[OsString]) -> Result<(), Stop> {
    let parsed =
        bu_opt::getopt_native(OPTIONS, args).map_err(|reason| Stop::Usage(Some(reason)))?;
    let mut names = Names::default();
    let (mut six, mut size, mut most, mut port) = (None, None, 30, 0);
    for option in &parsed.options {
        let value = option.value.unwrap_or_default();
        match option.name {
            "help" => return Ok(bu_diag::stdout(|out| out.write_all(HELP.as_bytes()))?),
            "version" => return Ok(bu_diag::print_version(DIAG.0, env!("CARGO_PKG_VERSION"))?),
            "4" | "6" => {
                if six
                    .replace(option.name == "6")
                    .is_some_and(|six| six != (option.name == "6"))
                {
                    let reason = "Only one -4 or -6 option may be specified";
                    return Err(Stop::Failed(bu_diag::TROUBLE, reason.into()));
                }
            }
            "n" => names.numeric = true,
            "b" => names.both = true,
            // 0 stands for the usual size, as it does for the port.
            "l" => size = Some(number(value, i32::MAX as u32)?).filter(|size| *size != 0),
            "m" => most = number(value, 255)?,
            "p" => port = number(value, 65535)?,
            _ => {}
        }
    }
    let [target] = parsed.operands.as_slice() else {
        return Err(Stop::Usage(None));
    };
    let mut host = *target;
    if port == 0 {
        port = PORT.into();
        if let Some(at) = target.as_bytes().iter().position(|b| *b == b'/') {
            port = number(OsStr::from_bytes(&target.as_bytes()[at + 1..]), 65535)?;
            host = OsStr::from_bytes(&target.as_bytes()[..at]);
        }
    }
    let target = resolve(host, six)?;
    let headers = trace::headers(target.is_ipv6());
    let size = size.unwrap_or(if target.is_ipv6() { 128_000 } else { 65535 });
    if size <= headers {
        return Err(Stop::new(format!(
            "pktlen must be within: {headers} < value <= {}",
            i32::MAX
        )));
    }
    let mut network = network::Network::new(target).map_err(|error| {
        if cfg!(target_os = "freebsd") && error.kind() == io::ErrorKind::PermissionDenied {
            return Stop::new("FreeBSD lets only root open an ICMP socket");
        }
        error.into()
    })?;
    let name = |ip| names.show(ip, |ip| bu_dns::find_name(ip, NAME_WAIT));
    let trace = trace::Trace::new(
        &mut network,
        name,
        io::LineWriter::new(bu_diag::FilterOutput),
    );
    trace
        .run(size, port, most as u8)
        .map_err(|error| Stop::new(bu_diag::write_error(&error)))
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();
    let (status, reason, usage) = match run(&args) {
        Ok(()) => return ExitCode::SUCCESS,
        Err(Stop::Failed(status, reason)) => (status, Some(reason), false),
        Err(Stop::Usage(reason)) => (USAGE, reason, true),
    };
    let mut stderr = bu_sys::messages().lock();
    if let Some(reason) = reason {
        let _ = stderr.write_all(&[b"tracepath: ", reason.as_bytes(), b"\n"].concat());
    }
    if usage {
        let _ = write!(stderr, "\n{HELP}");
    }
    status.into()
}

/// A UDP socket of the family of the address.
fn socket(target: SocketAddr) -> io::Result<UdpSocket> {
    bu_inet::udp(target, None)
}
