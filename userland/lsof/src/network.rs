use bu_holds::{
    escaped,
    net::{Endpoint, Inet, Names, Protocol, Socket},
};
use std::{
    cell::RefCell,
    collections::HashMap,
    io,
    net::{IpAddr, Ipv6Addr},
    ops::RangeInclusive,
    time::Duration,
};

/// How long a name server has for a name.
const NAME_WAIT: Duration = Duration::from_secs(2);

// lsof(8) -i: one address per option. Ports within an address are alternatives.
#[derive(Default)]
pub struct Filter {
    /// The address as it was given.
    pub text: Vec<u8>,
    pub found: bool,
    six: Option<bool>,
    protocol: Option<Protocol>,
    hosts: Vec<IpAddr>,
    ports: Vec<(Protocol, RangeInclusive<u16>)>,
}
fn split(raw: &[u8], sep: u8) -> (&[u8], Option<&[u8]>) {
    match raw.iter().position(|&b| b == sep) {
        Some(i) => (&raw[..i], Some(&raw[i + 1..])),
        None => (raw, None),
    }
}
impl Filter {
    pub fn parse(raw: &[u8], display: &Display) -> Result<Self, String> {
        let names = &display.names;
        let shown = |raw: &[u8]| String::from_utf8_lossy(&escaped(raw)).into_owned();
        let mut filter = Self {
            text: raw.to_vec(),
            ..Self::default()
        };
        let mut addr = raw;
        for (digit, six) in [(b"4", false), (b"6", true)] {
            if let Some(rest) = raw.strip_prefix(digit) {
                (addr, filter.six) = (rest, Some(six));
            }
        }
        // An IPv6 address stands in brackets, since it has colons of its own.
        let bracket = addr.windows(2).position(|w| w == b"@[");
        let end = bracket.and_then(|at| {
            let close = addr[at..].iter().position(|&b| b == b']')?;
            Some((at, at + close))
        });
        let (protocol, host, ports) = if let Some((at, close)) = end {
            let host = std::str::from_utf8(&addr[at + 2..close]).ok();
            let six = host.and_then(|v| v.parse::<Ipv6Addr>().ok());
            let Some(six) = six else {
                return Err("unacceptable Internet address".into());
            };
            filter.hosts = vec![IpAddr::from(six).to_canonical()];
            let ports = match &addr[close + 1..] {
                [] => None,
                [b':', ports @ ..] => Some(ports),
                _ => return Err("unacceptable Internet address".into()),
            };
            (&addr[..at], None, ports)
        } else {
            let (addr, ports) = split(addr, b':');
            let (protocol, host) = split(addr, b'@');
            (protocol, host, ports)
        };
        if !protocol.is_empty() {
            filter.protocol = Some(if protocol.eq_ignore_ascii_case(b"tcp") {
                Protocol::Tcp
            } else if protocol.eq_ignore_ascii_case(b"udp") {
                Protocol::Udp
            } else {
                return Err(format!("unknown protocol name ({})", shown(protocol)));
            });
        }
        if let Some(host) = host {
            filter.hosts = names.addresses(host);
            if host.is_empty() {
                return Err("unacceptable Internet address".into());
            }
            if filter.hosts.is_empty() && display.live {
                filter.hosts = bu_inet::host(host).map_or_else(|_| Vec::new(), |found| found.1);
            }
            if filter.hosts.is_empty() {
                return Err(format!("unknown host name ({})", shown(host)));
            }
        }
        if let Some(ports) = ports {
            for item in ports.split(|&b| b == b',') {
                if item.is_empty() {
                    return Err("unacceptable port specification".into());
                }
                // A service name may itself contain a hyphen.
                let (start, end) = if item.first().is_some_and(u8::is_ascii_digit) {
                    split(item, b'-')
                } else {
                    (item, None)
                };
                let before = filter.ports.len();
                for proto in [Protocol::Tcp, Protocol::Udp] {
                    if filter.protocol.is_some_and(|p| p != proto) {
                        continue;
                    }
                    let Some(low) = names.port(proto, start) else {
                        continue;
                    };
                    let high = if let Some(end) = end {
                        let Some(n) = names.port(proto, end) else {
                            continue;
                        };
                        n
                    } else {
                        low
                    };
                    if low > high {
                        return Err(format!("invalid port range ({})", shown(item)));
                    }
                    filter.ports.push((proto, low..=high));
                }
                if before == filter.ports.len() {
                    let protocol = filter.protocol.map(|p| format!(" for {}", p.name()));
                    let protocol = protocol.unwrap_or_default();
                    return Err(format!("unknown service {}{protocol}", shown(item)));
                }
            }
        }
        Ok(filter)
    }

    pub fn accepts(&self, proto: Protocol) -> bool {
        self.protocol.is_none_or(|p| p == proto)
    }

    pub fn matches(&self, s: &Inet) -> bool {
        let endpoint = |(addr, port): Endpoint| {
            (self.hosts.is_empty() || self.hosts.contains(&addr.to_canonical()))
                && (self.ports.is_empty()
                    || self
                        .ports
                        .iter()
                        .any(|(proto, range)| *proto == s.protocol && range.contains(&port)))
        };
        self.accepts(s.protocol)
            && self.six.is_none_or(|six| six == s.local.0.is_ipv6())
            && (endpoint(s.local) || s.peer.is_some_and(endpoint))
    }
}

/// The TCP states, by their number in proc_net_tcp(5).
const STATES: [&str; 13] = [
    "CLOSED",
    "ESTABLISHED",
    "SYN_SENT",
    "SYN_RECV",
    "FIN_WAIT1",
    "FIN_WAIT2",
    "TIME_WAIT",
    "CLOSE",
    "CLOSE_WAIT",
    "LAST_ACK",
    "LISTEN",
    "CLOSING",
    "NEW_SYN_RECV",
];
/// The TCP states of -s to show, or to leave out.
#[derive(Default)]
pub struct States {
    wanted: Vec<u8>,
    excluded: Vec<u8>,
}
impl States {
    pub fn add(&mut self, raw: &[u8]) -> io::Result<()> {
        let shown = |raw: &[u8]| String::from_utf8_lossy(&escaped(raw)).into_owned();
        let (protocol, Some(states)) = split(raw, b':') else {
            return crate::options::refuse(format!("unknown -s protocol: \"{}\"", shown(raw)));
        };
        if protocol.eq_ignore_ascii_case(b"udp") {
            return crate::options::refuse(format!("no UDP state names available: {}", shown(raw)));
        }
        if !protocol.eq_ignore_ascii_case(b"tcp") {
            let protocol = shown(protocol);
            return crate::options::refuse(format!("unknown -s protocol: \"{protocol}\""));
        }
        for item in states.split(|&b| b == b',') {
            let name = item.strip_prefix(b"^").unwrap_or(item);
            let known = |state: &&str| state.as_bytes().eq_ignore_ascii_case(name);
            let Some(number) = STATES.iter().position(known) else {
                return crate::options::refuse(format!("unknown TCP state name: {}", shown(name)));
            };
            let list = if name.len() < item.len() {
                &mut self.excluded
            } else {
                &mut self.wanted
            };
            list.push(number as u8);
        }
        Ok(())
    }
    pub fn admits(&self, socket: &Socket) -> bool {
        match socket {
            Socket::Inet(s) if s.protocol == Protocol::Tcp => {
                (self.wanted.is_empty() || self.wanted.contains(&s.state))
                    && !self.excluded.contains(&s.state)
            }
            // A UDP socket has none of the states.
            Socket::Inet(_) => self.wanted.is_empty(),
            _ => true,
        }
    }
}

/// A socket's TYPE, DEVICE, NODE, and NAME, with its state apart.
pub struct Row {
    pub kind: &'static str,
    pub device: Vec<u8>,
    /// The protocol, where it takes the place of the inode.
    pub protocol: Option<String>,
    pub name: Vec<u8>,
    pub state: Option<&'static str>,
    pub queues: Option<(u64, u64)>,
}
pub struct Display {
    pub names: Names,
    /// Whether name servers are asked: not for the copied files of another system.
    live: bool,
    asked: RefCell<HashMap<IpAddr, Option<Vec<u8>>>>,
    pub numeric_hosts: bool,
    pub numeric_ports: bool,
    /// The letters of -T: q for the queues, and s for the state.
    pub info: Option<Vec<u8>>,
}
impl Display {
    pub fn new(names: Names, live: bool) -> Self {
        Self {
            names,
            live,
            asked: RefCell::default(),
            numeric_hosts: false,
            numeric_ports: false,
            info: None,
        }
    }
    fn host(&self, ip: IpAddr) -> Option<Vec<u8>> {
        if self.numeric_hosts {
            return None;
        }
        if let Some(name) = self.names.host(ip) {
            return Some(name.to_vec());
        }
        let ask = || self.live.then(|| bu_dns::name_of(ip, NAME_WAIT))?;
        let mut asked = self.asked.borrow_mut();
        asked.entry(ip).or_insert_with(ask).clone()
    }
    fn endpoint(&self, out: &mut Vec<u8>, proto: Protocol, (ip, port): Endpoint) {
        // An IPv4 address that an IPv6 socket holds shows as itself.
        let ip = ip.to_canonical();
        if ip.is_unspecified() {
            out.push(b'*');
        } else if let Some(name) = self.host(ip) {
            out.extend(escaped(&name));
        } else if ip.is_ipv6() {
            out.extend(format!("[{ip}]").bytes());
        } else {
            out.extend(ip.to_string().bytes());
        }
        out.push(b':');
        if port == 0 {
            out.push(b'*');
        } else if let Some(name) = self
            .names
            .service(proto, port)
            .filter(|_| !self.numeric_ports)
        {
            out.extend(escaped(name));
        } else {
            out.extend(port.to_string().bytes());
        }
    }

    /// What the NAME column adds: the state, and with -Tq the queues.
    pub fn facts(&self, row: &Row) -> Option<Vec<String>> {
        let letters = self.info.as_deref().unwrap_or(b"s");
        if letters.is_empty() {
            return None;
        }
        let mut facts = Vec::new();
        if letters.contains(&b's') {
            facts.extend(row.state.map(str::to_owned));
        }
        if letters.contains(&b'q') {
            for (name, n) in ["QR", "QS"]
                .iter()
                .zip(row.queues.iter().flat_map(|q| [q.1, q.0]))
            {
                facts.push(format!("{name}={n}"));
            }
        }
        Some(facts)
    }
    pub fn row(&self, socket: &Socket, inode: u64) -> Row {
        let mut row = Row {
            kind: "",
            device: Vec::new(),
            protocol: None,
            name: Vec::new(),
            state: None,
            queues: None,
        };
        match socket {
            Socket::Inet(s) => {
                row.kind = if s.local.0.is_ipv6() { "IPv6" } else { "IPv4" };
                row.device = inode.to_string().into_bytes();
                row.protocol = Some(s.protocol.name().to_ascii_uppercase());
                self.endpoint(&mut row.name, s.protocol, s.local);
                if let Some(peer) = s.peer {
                    row.name.extend(b"->");
                    self.endpoint(&mut row.name, s.protocol, peer);
                }
                if s.protocol == Protocol::Tcp {
                    let state = STATES.get(usize::from(s.state));
                    row.state = Some(state.copied().unwrap_or("UNKNOWN"));
                }
                row.queues = Some(s.queues);
            }
            Socket::Unix {
                address,
                path,
                kind,
                listening,
                state,
            } => {
                row.kind = "unix";
                row.device = [b"0x", &address[..]].concat();
                row.name = escaped(path);
                if !row.name.is_empty() {
                    row.name.push(b' ');
                }
                row.name.extend(b"type=");
                row.name.extend(kind_name(*kind).bytes());
                // The states of proc_net_unix(5).
                row.state = match state {
                    _ if *listening => Some("LISTEN"),
                    1 => Some("UNCONNECTED"),
                    2 => Some("CONNECTING"),
                    3 => Some("CONNECTED"),
                    4 => Some("DISCONNECTING"),
                    _ => None,
                };
            }
            Socket::Raw { six, name } => {
                row.kind = if *six { "raw6" } else { "raw" };
                row.name = escaped(name);
            }
            Socket::Netlink(family) => {
                row.kind = "netlink";
                row.name = match NETLINK.iter().find(|(number, _)| number == family) {
                    Some((_, name)) => name.as_bytes().to_vec(),
                    None => format!("PROTO={family}").into_bytes(),
                };
            }
            Socket::Packet { kind, protocol } => {
                row.kind = "pack";
                row.device = inode.to_string().into_bytes();
                row.protocol = Some(match PACKET.iter().find(|(number, _)| number == protocol) {
                    Some((_, name)) => (*name).to_owned(),
                    None => protocol.to_string(),
                });
                row.name = format!("type=SOCK_{}", kind_name(*kind)).into_bytes();
            }
        }
        row
    }
}
/// The socket types of socket(2), with Linux's numbers.
fn kind_name(kind: u16) -> &'static str {
    match kind {
        1 => "STREAM",
        2 => "DGRAM",
        3 => "RAW",
        4 => "RDM",
        5 => "SEQPACKET",
        6 => "DCCP",
        10 => "PACKET",
        _ => "UNKNOWN",
    }
}
/// The families of netlink(7).
const NETLINK: [(u16, &str); 19] = [
    (0, "ROUTE"),
    (1, "UNUSED"),
    (2, "USERSOCK"),
    (3, "FIREWALL"),
    (4, "INET_DIAG"),
    (5, "NFLOG"),
    (6, "XFRM"),
    (7, "SELINUX"),
    (8, "ISCSI"),
    (9, "AUDIT"),
    (10, "FIB_LOOKUP"),
    (11, "CONNECTOR"),
    (12, "NETFILTER"),
    (13, "IP6_FW"),
    (14, "DNRTMSG"),
    (15, "KOBJECT_UEVENT"),
    (16, "GENERIC"),
    (18, "SCSITRANSPORT"),
    (19, "ECRYPTFS"),
];
/// The protocols of packet(7), by their EtherType.
const PACKET: [(u16, &str); 4] = [
    (0x0003, "ALL"),
    (0x0800, "IP"),
    (0x0806, "ARP"),
    (0x86dd, "IPV6"),
];
