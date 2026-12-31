//! The options.
use bu_inet::Family;
use bu_opt::{Arg::*, Spec};
use std::{
    ffi::{OsStr, OsString},
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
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
  -UL                    the same with UDP-Lite
  -D, --dccp             send the request that opens a DCCP connection (port 33434)
  -P, --protocol=N       send packets of this protocol, by number or name
  -M, --module=NAME      the same by name: default, icmp, tcp, udp, udplite, dccp,
                           or raw (protocol 253)
  -O, --options=LIST     details of the packets; -O help lists those of a kind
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
  -e, --extensions       show what routers add to their errors, such as the MPLS
                           labels of the packet
  -A, --as-path-lookups  show which autonomous systems an address belongs to,
                           as the registry at whois.radb.net has it
  -F, --dont-fragment    do not let routers cut packets up
      --mtu              find the size that fits each hop (with -F -N 1)
      --back             show how many hops an answer took, if not as many
  -g, --gateway=HOST     go by way of this router; repeat it, or use commas, for up
                           to eight, or 127 with IPv6, where a number may stand
                           first: the type of the routing header (2)
  -i, --interface=NAME   send through this interface
  -s, --source=ADDRESS   send from this address
  -t, --tos=N            the type of service, or traffic class
  -l, --flowlabel=N      the flow label of IPv6 packets
      --fwmark=N         the firewall mark of the packets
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
    /// UDP-Lite (RFC 3828).
    Lite,
    Dccp,
    /// Any protocol, without a header of its own.
    Raw,
}

impl Method {
    const NAMES: [(&'static str, Self); 7] = [
        ("default", Self::Ports),
        ("icmp", Self::Icmp),
        ("tcp", Self::Tcp),
        ("udp", Self::Udp),
        ("udplite", Self::Lite),
        ("dccp", Self::Dccp),
        ("raw", Self::Raw),
    ];

    /// What `-O help` says.
    fn details(self) -> &'static str {
        match self {
            Self::Ports | Self::Udp => "This kind has no options for -O.",
            Self::Icmp => "raw                  use only a raw socket
dgram                use only an ICMP socket, which needs no privilege",
            Self::Tcp => "syn, ack, fin, rst, psh, urg, ece, cwr
                     set these flags (default syn)
flags=N              set exactly these flags
ecn                  set ECE and CWR, which ask for congestion notification
sack                 send the option for selective acknowledgment
timestamps           send the option for time stamps
window_scaling       send the option for large windows
sysctl               send those of these four that the system uses, which is the
                       default
fastopen             ask for a TCP Fast Open cookie
mss[=N]              send this largest segment, and show a router that changes it
info                 show the flags and options of the host's answer",
            Self::Lite => "coverage=N           the bytes that the checksum covers (default 8, the header)",
            Self::Dccp => "service=N            the service code (default 1885957735)",
            Self::Raw => "protocol=N           the protocol, by number or name (default 253)",
        }
    }
}

/// What a TCP segment has besides its ports (RFC 9293).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tcp {
    pub flags: u8,
    /// The largest segment, if the segment opens a connection.
    pub largest: Option<u16>,
    pub sack: bool,
    pub times: bool,
    pub scale: bool,
    pub fast: bool,
}

/// The flags of a TCP header from the lowest bit on.
pub const FLAGS: [&str; 8] = ["fin", "syn", "rst", "psh", "ack", "urg", "ece", "cwr"];
pub const SYN: u8 = 2;
/// ECE and CWR (RFC 3168, section 6.1.1).
const ECN: u8 = 0xc0;

/// The options of a kind, from -O.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Details {
    /// Only a raw socket, or only the other kind.
    pub raw: Option<bool>,
    pub tcp: Tcp,
    /// Whether to show a router that changes the largest segment.
    pub changes: bool,
    /// Whether to show the flags and options of the host's answer.
    pub answer: bool,
    pub coverage: Option<i32>,
    pub service: u32,
    pub protocol: u8,
}

/// The number of a protocol, which the system's list has by its name too.
fn protocol(text: &str) -> Option<u8> {
    text.parse().ok().or_else(|| {
        let table = bu_inet::config("/etc/protocols").unwrap_or_default();
        String::from_utf8_lossy(&table).lines().find_map(|line| {
            let mut words = line.split('#').next()?.split_whitespace();
            let (name, number) = (words.next()?, words.next()?);
            (name == text || words.any(|word| word == text)).then(|| number.parse().ok())?
        })
    })
}

/// Whether the system sends a TCP option: a file with a number for each.
fn used(name: &str) -> bool {
    let text = std::fs::read_to_string(format!("/proc/sys/net/ipv4/tcp_{name}"));
    text.map_or(true, |text| text.trim() != "0")
}

/// Read the words of -O.
fn details(method: Method, words: &[String], asked: Option<u8>) -> Result<Details, OsString> {
    let mut o = Details { service: 1885957735, protocol: asked.unwrap_or(253), ..Details::default() };
    let (mut flags, mut largest, mut own, mut ecn) = (None, None, false, false);
    for word in words {
        let (name, value) = word.split_once('=').map_or((&word[..], None), |(a, b)| (a, Some(b)));
        let invalid = || OsString::from(format!("invalid value for -O {name}: {}", value.unwrap_or("")));
        let count = |limit: u64| {
            let n = value.and_then(|value| number(OsStr::new(value)));
            n.filter(|n| *n <= limit).ok_or_else(invalid)
        };
        let flag = FLAGS.iter().position(|flag| *flag == name);
        match (method, name, flag) {
            (Method::Ports | Method::Udp, ..) => {}
            (Method::Icmp, "raw" | "dgram", _) if value.is_none() => {
                if o.raw.is_some_and(|raw| raw != (name == "raw")) {
                    return Err("-O takes raw or dgram, and not both".into());
                }
                o.raw = Some(name == "raw");
            }
            (Method::Lite, "coverage", _) => o.coverage = Some(count(0xffff)? as i32),
            (Method::Dccp, "service", _) => o.service = count(u32::MAX.into())? as u32,
            (Method::Raw, "protocol", _) => {
                o.protocol = value.and_then(protocol).ok_or_else(invalid)?;
            }
            (Method::Tcp, "flags", _) => flags = Some(count(0xffff)? as u8),
            (Method::Tcp, "mss", _) => {
                largest = value.map(|_| count(0xffff)).transpose()?;
                o.changes = true;
            }
            (Method::Tcp, _, Some(bit)) if value.is_none() => {
                flags = Some(flags.unwrap_or(0) | 1 << bit);
            }
            (Method::Tcp, _, _) if value.is_none() => match name {
                "ecn" => ecn = true,
                "sack" => o.tcp.sack = true,
                "timestamps" => o.tcp.times = true,
                "window_scaling" => o.tcp.scale = true,
                "sysctl" => own = true,
                "fastopen" => o.tcp.fast = true,
                "info" => o.answer = true,
                // Each port here is one that nobody uses, so there is nothing to allow.
                "reuse" => {}
                _ => return Err(format!("unknown value for -O: {word}").into()),
            },
            _ => return Err(format!("unknown value for -O: {word}").into()),
        }
    }
    let given = ecn || o.tcp.sack || o.tcp.times || o.tcp.scale;
    if own || !given && flags.is_none() {
        o.tcp.sack |= used("sack");
        o.tcp.times |= used("timestamps");
        o.tcp.scale |= used("window_scaling");
        let text = std::fs::read_to_string("/proc/sys/net/ipv4/tcp_ecn");
        // 2 only answers the request of others.
        ecn |= text.is_ok_and(|text| text.trim() == "1");
    }
    o.tcp.flags = flags.unwrap_or(SYN);
    if o.tcp.flags & SYN != 0 {
        o.tcp.flags |= if ecn { ECN } else { 0 };
        // 0 is the size that the version of IP needs.
        o.tcp.largest = Some(largest.unwrap_or(0) as u16);
    }
    o.tcp.fast &= o.tcp.flags & SYN != 0;
    Ok(o)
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
    pub label: Option<u32>,
    pub mark: Option<u32>,
    pub extensions: bool,
    pub details: Details,
}

pub enum Request {
    Trace(Box<Options>),
    Help,
    /// What -O help says.
    Details(&'static str),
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
        label: None,
        mark: None,
        extensions: false,
        details: Details::default(),
    };
    let mut words = Vec::new();
    let mut asked = None;
    let alone = (Duration::from_secs(5), 0., 0.);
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
            "L" if o.method == Method::Udp => o.method = Method::Lite,
            "L" => return Err("option -L goes with -U, as in -UL".into()),
            "dccp" => o.method = Method::Dccp,
            "protocol" => {
                o.method = Method::Raw;
                asked = Some(value.to_str().and_then(protocol).ok_or_else(invalid)?);
            }
            "module" => {
                let known = Method::NAMES.iter().find(|(name, _)| value == *name);
                o.method = known.ok_or_else(invalid)?.1;
            }
            "options" => words.extend(
                value.to_str().ok_or_else(invalid)?.split(',').map(str::to_string),
            ),
            "extensions" => o.extensions = true,
            "flowlabel" => {
                let label = u32::try_from(count()?).ok().filter(|label| *label < 1 << 20);
                o.label = Some(label.ok_or_else(invalid)?);
            }
            "fwmark" => o.mark = Some(u32::try_from(count()?).map_err(|_| invalid())?),
            "port" => o.port = Some(port()?),
            "sport" => {
                o.from_port = port()?;
                o.window = 1;
                (o.wait, o.here, o.near) = alone;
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
            "mtu" => (o.mtu, o.whole) = (true, true),
            "back" => o.back = true,
            "gateway" => o.gateways.extend(listed(value)),
            "interface" => o.interface = Some(value.into()),
            "source" => o.source = Some(value.into()),
            "tos" => {
                let class = count()?;
                o.class = Some(u8::try_from(class).map_err(|_| invalid())?.into());
            }
            "r" => o.near_only = true,
            _ => o.debug = true,
        }
    }
    if words.iter().any(|word| word == "help") {
        return Ok(Request::Details(o.method.details()));
    }
    words.retain(|word| !word.is_empty());
    o.details = details(o.method, &words, asked)?;
    if o.method == Method::Raw && !parsed.options.iter().any(|option| option.name == "wait") {
        (o.wait, o.here, o.near) = alone;
    }
    // Nothing tells the answers to raw packets apart, and not always those to requests of DCCP from
    // one port, so there is one on the way at a time.
    let alike = o.method == Method::Raw || o.method == Method::Dccp && o.from_port != 0;
    if o.mtu || alike {
        // One size at a time, whatever -N says.
        o.window = 1;
    }
    if o.first > o.last {
        return Err("first hop out of range".into());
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

/// The routing header of this type that sends IPv6 packets by way of these routers (RFC 8200,
/// section 4.4, and RFC 6275, section 6.4). The system writes the next header, and changes the
/// host's address for the first router's.
pub fn routing_header(kind: u8, gateways: &[Ipv6Addr]) -> Vec<u8> {
    let Ok(count) = u8::try_from(gateways.len()) else {
        return Vec::new();
    };
    if count == 0 {
        return Vec::new();
    }
    let mut header = vec![0, 2 * count, kind, count, 0, 0, 0, 0];
    header.extend(gateways.iter().flat_map(Ipv6Addr::octets));
    header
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
    // The hosts file can have an address of one kind, and the name servers one of the other.
    let found = bu_inet::endpoints_of(bytes, 0, family);
    let found = found.map_err(|error| fail(bu_inet::lookup_reason(&error)))?;
    found.into_iter().next().ok_or_else(|| fail(bu_inet::NO_HOST))
}
