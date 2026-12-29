//! The options.
use bu_inet::Family;
use bu_opt::{Arg::*, Spec};
use std::{
    ffi::{OsStr, OsString},
    net::{IpAddr, Ipv4Addr},
    time::Duration,
};

pub const HELP: &str = "Usage: traceroute [OPTION]... HOST [LENGTH]
Print the routers that packets to HOST pass, with the time that each took to
answer. LENGTH is the size of a packet with its IP header (default 60, or 80
for IPv6).

  -4                     use IPv4 only
  -6                     use IPv6 only
  -I, --icmp             send ICMP echo requests, and not UDP
  -T, --tcp              send the first packet of a TCP connection (port 80)
  -U, --udp              send UDP to one port (53), and not to a new one each time
  -M, --module=NAME      the same by name: default, icmp, tcp, or udp
  -p, --port=N           the port to send to, the first one for the default
                           method (33434), or the first ICMP sequence number
      --sport=N          the port to send from; it goes with -N 1 -w 5
  -f, --first=N          start at hop N
  -m, --max-hops=N       stop after hop N (default 30)
  -q, --queries=N        probes for each hop, at most 10 (default 3)
  -N, --sim-queries=N    probes on the way at once (default 16)
  -w, --wait=MAX[,HERE[,NEAR]]
                         seconds to wait for an answer (default 5), and at most
                           HERE times as long as an answer from the same hop took
                           (3), or NEAR times one from a later hop (10); with
                           MAX alone, always wait that long
  -z, --sendwait=TIME    the least time between probes: seconds, or milliseconds
                           if it is over 10
  -n                     print addresses only, without names
  -A, --as-path-lookups  show which autonomous systems an address belongs to,
                           as the registry at whois.radb.net has it
  -F, --dont-fragment    do not let routers cut packets up
      --mtu              find the size that fits each hop (with -F -N 1)
      --back             show how many hops an answer took, if not as many
  -g, --gateway=HOST     go by way of this router (IPv4 only); repeat it, or use
                           commas, for up to eight
  -i, --interface=NAME   send through this interface
  -s, --source=ADDRESS   send from this address
  -t, --tos=N            the type of service, or traffic class
  -r                     send only to a host on an attached network
  -d, --debug            set SO_DEBUG on the sockets
  -V, --version          show the version and exit
      --help             show this help and exit";

const SPECS: &[Spec] = &[
    Spec::short_only("4", '4'),
    Spec::short_only("6", '6'),
    Spec::new("icmp", Some('I'), Flag),
    Spec::new("tcp", Some('T'), Flag),
    Spec::new("udp", Some('U'), Flag),
    Spec::new("module", Some('M'), Required),
    Spec::new("port", Some('p'), Required),
    Spec::new("sport", None, Required),
    Spec::new("first", Some('f'), Required),
    Spec::new("max-hops", Some('m'), Required),
    Spec::new("queries", Some('q'), Required),
    Spec::new("sim-queries", Some('N'), Required),
    Spec::new("wait", Some('w'), Required),
    Spec::new("sendwait", Some('z'), Required),
    Spec::short_only("n", 'n'),
    Spec::new("as-path-lookups", Some('A'), Flag),
    Spec::new("dont-fragment", Some('F'), Flag),
    Spec::new("mtu", None, Flag),
    Spec::new("back", None, Flag),
    Spec::new("gateway", Some('g'), Required),
    Spec::new("interface", Some('i'), Required),
    Spec::new("source", Some('s'), Required),
    Spec::new("tos", Some('t'), Required),
    Spec::short_only("r", 'r'),
    Spec::new("debug", Some('d'), Flag),
    Spec::new("version", Some('V'), Flag),
    Spec::new("help", None, Flag),
    // What the original has besides.
    Spec::new("extensions", Some('e'), Flag),
    Spec::new("flowlabel", Some('l'), Required),
    Spec::new("fwmark", None, Required),
    Spec::new("options", Some('O'), Required),
    Spec::new("dccp", Some('D'), Flag),
    Spec::new("protocol", Some('P'), Required),
    Spec::short_only("L", 'L'),
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Method {
    /// UDP to a new port for each probe.
    #[default]
    Ports,
    Udp,
    Icmp,
    Tcp,
}

pub struct Options {
    pub host: OsString,
    pub family: Family,
    pub method: Method,
    pub first: u8,
    pub last: u8,
    /// Probes for each hop.
    pub queries: usize,
    /// Probes on the way at once.
    pub window: usize,
    pub wait: Duration,
    /// How much longer to wait than an answer took from the same hop, and from a later one. 0
    /// leaves them out.
    pub here: f64,
    pub near: f64,
    pub pause: Duration,
    pub port: Option<u16>,
    pub from_port: u16,
    /// The size of a packet, if it is given.
    pub length: Option<usize>,
    pub names: bool,
    pub systems: bool,
    pub whole: bool,
    pub mtu: bool,
    pub back: bool,
    pub gateways: Vec<OsString>,
    pub interface: Option<OsString>,
    pub source: Option<OsString>,
    pub class: Option<i32>,
    pub near_only: bool,
    pub debug: bool,
}

pub enum Request {
    Trace(Box<Options>),
    Help,
    Version,
}

/// A whole number, in decimal or in hexadecimal.
fn number(text: &OsStr) -> Option<u64> {
    let text = text.to_str()?;
    match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        Some(digits) => u64::from_str_radix(digits, 16).ok(),
        None => text.parse().ok(),
    }
}

/// A number of seconds, which has to fit in a time.
fn seconds(text: &str) -> Option<f64> {
    let value: f64 = text.parse().ok()?;
    (0. ..=1e6).contains(&value).then_some(value)
}

/// Hosts in one word, with commas between them.
fn listed(value: &OsStr) -> impl Iterator<Item = OsString> + '_ {
    let words = value.to_str().unwrap_or("").split(',');
    words.filter(|word| !word.is_empty()).map(OsString::from)
}

pub fn parse(args: &[OsString]) -> Result<Request, OsString> {
    let parsed = bu_opt::getopt_native(SPECS, args)?;
    let mut o = Options {
        host: OsString::new(),
        family: Family::Any,
        method: Method::Ports,
        first: 1,
        last: 30,
        queries: 3,
        window: 16,
        wait: Duration::from_secs(5),
        here: 3.,
        near: 10.,
        pause: Duration::ZERO,
        port: None,
        from_port: 0,
        length: None,
        names: true,
        systems: false,
        whole: false,
        mtu: false,
        back: false,
        gateways: Vec::new(),
        interface: None,
        source: None,
        class: None,
        near_only: false,
        debug: false,
    };
    for option in &parsed.options {
        let value = option.value.unwrap_or_default();
        let invalid = || {
            let mut text = OsString::from(format!("invalid value for {}: ", option.name));
            text.push(value);
            text
        };
        let count = || number(&value).ok_or_else(invalid);
        let port = || {
            let port = number(&value).and_then(|port| u16::try_from(port).ok());
            port.ok_or_else(invalid)
        };
        match option.name {
            "help" => return Ok(Request::Help),
            "version" => return Ok(Request::Version),
            "4" => o.family = Family::V4,
            "6" => o.family = Family::V6,
            "icmp" => o.method = Method::Icmp,
            "tcp" => o.method = Method::Tcp,
            "udp" => o.method = Method::Udp,
            "module" => {
                o.method = match value.to_str() {
                    Some("default") => Method::Ports,
                    Some("icmp") => Method::Icmp,
                    Some("tcp") => Method::Tcp,
                    Some("udp") => Method::Udp,
                    _ => return Err(invalid()),
                }
            }
            "port" => o.port = Some(port()?),
            "sport" => {
                o.from_port = port()?;
                o.window = 1;
                (o.wait, o.here, o.near) = (Duration::from_secs(5), 0., 0.);
            }
            "first" => {
                let first = count()?;
                o.first = u8::try_from(first)
                    .ok()
                    .filter(|first| *first > 0)
                    .ok_or("first hop out of range")?;
            }
            "max-hops" => {
                let last = count()?;
                o.last = u8::try_from(last).map_err(|_| "max hops cannot be more than 255")?;
            }
            "queries" => {
                let queries = count()?;
                if !(1..=10).contains(&queries) {
                    return Err("no more than 10 probes per hop".into());
                }
                o.queries = queries as usize;
            }
            "sim-queries" => o.window = count()?.clamp(1, 512) as usize,
            "wait" => {
                let text = value.to_str().ok_or_else(invalid)?;
                let mut parts = text.split([',', '/']).map(seconds);
                let mut next = |default| parts.next().unwrap_or(Some(default)).ok_or_else(invalid);
                let alone = !text.contains([',', '/']);
                o.wait = Duration::from_secs_f64(next(5.)?);
                o.here = next(if alone { 0. } else { 3. })?;
                o.near = next(if alone { 0. } else { 10. })?;
                if parts.next().is_some() {
                    return Err(invalid());
                }
            }
            "sendwait" => {
                let time = value.to_str().and_then(seconds).ok_or_else(invalid)?;
                o.pause = Duration::from_secs_f64(if time > 10. { time / 1000. } else { time });
            }
            "n" => o.names = false,
            "as-path-lookups" => o.systems = true,
            "dont-fragment" => o.whole = true,
            "mtu" => (o.mtu, o.whole, o.window) = (true, true, 1),
            "back" => o.back = true,
            "gateway" => o.gateways.extend(listed(value)),
            "interface" => o.interface = Some(value.into()),
            "source" => o.source = Some(value.into()),
            "tos" => {
                let class = count()?;
                o.class = Some(u8::try_from(class).map_err(|_| invalid())?.into());
            }
            "r" => o.near_only = true,
            "debug" => o.debug = true,
            other => {
                let option = match other {
                    "extensions" => "-e",
                    "flowlabel" => "-l",
                    "options" => "-O",
                    "dccp" => "-D",
                    "protocol" => "-P",
                    "L" => "-L",
                    _ => "--fwmark",
                };
                return Err(format!("option {option} is not supported").into());
            }
        }
    }
    if o.first > o.last {
        return Err("first hop out of range".into());
    }
    if o.gateways.len() > 8 {
        return Err("no more than 8 gateways".into());
    }
    let mut operands = parsed.operands.iter();
    let Some(host) = operands.next() else {
        return match args {
            [] => Ok(Request::Help),
            _ => Err("missing host".into()),
        };
    };
    o.host = host.into();
    if let Some(length) = operands.next() {
        let Some(size) = number(length) else {
            let mut text = OsString::from("invalid packet length: ");
            text.push(length);
            return Err(text);
        };
        if size > 65000 {
            return Err(format!("too big packetlen {size} specified").into());
        }
        o.length = Some(size as usize);
    }
    if let Some(extra) = operands.next() {
        let mut text = OsString::from("extra operand: ");
        text.push(extra);
        return Err(text);
    }
    Ok(Request::Trace(Box::new(o)))
}

/// The IPv4 option that sends packets by way of these routers (RFC 791, loose source and record
/// route), after one byte that does nothing, so that it ends on a word. The list starts with the
/// first router, which the kernel takes out of it (ip(4) of FreeBSD), and ends with the host.
pub fn source_route(gateways: &[Ipv4Addr], host: Ipv4Addr) -> Vec<u8> {
    if gateways.is_empty() {
        return Vec::new();
    }
    let mut option = vec![1, 131, 3 + 4 * (gateways.len() as u8 + 1), 4];
    option.extend(gateways.iter().chain([&host]).flat_map(Ipv4Addr::octets));
    option
}

/// The address of a host, as a word that says why there is none otherwise.
pub fn address(host: &OsStr, family: Family) -> Result<std::net::SocketAddr, OsString> {
    let fail = |reason: &str| {
        let mut text = host.to_os_string();
        text.push(": ");
        text.push(reason);
        text
    };
    let bytes = host.as_encoded_bytes();
    if bytes.is_empty() {
        return Err(fail("Name or service not known"));
    }
    if let Some(ip) = bu_inet::inet_aton(bytes) {
        if family == Family::V6 {
            return Err(fail("Address family for hostname not supported"));
        }
        return Ok((IpAddr::from(ip), 0).into());
    }
    let found = bu_inet::endpoints_of(bytes, 0, Family::Any)
        .map_err(|error| fail(bu_inet::lookup_reason(&error)))?;
    let literal = bu_inet::numeric(bytes, 0).is_some();
    found.into_iter().find(|address| family.has(address)).ok_or_else(|| {
        fail(if literal {
            "Address family for hostname not supported"
        } else {
            "Name or service not known"
        })
    })
}
