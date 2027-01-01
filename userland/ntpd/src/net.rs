//! The sockets. Each address of this host has its own, so an answer leaves
//! from the address that was asked. Two more are bound to all addresses: what
//! arrives there is for an address that is not listened on, and is dropped.
use crate::{
    config::{Interfaces, Listen},
    log::Log,
    stamp::Stamp,
};
use bu_sys::{
    socket::{self, Kind, Setting},
    udp::{self, Inbox},
};
use std::{
    io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV6, UdpSocket},
    os::fd::{AsFd, BorrowedFd},
    time::{Duration, Instant},
};

pub(super) const PORT: u16 = 123;
/// The packets that one socket gives in a turn, so that a flood on one does
/// not keep the others waiting.
const TURN: usize = 64;
/// More than any request or answer that is taken.
const LARGEST: usize = 2048;

pub(super) struct Port {
    pub number: usize,
    pub name: String,
    pub address: SocketAddr,
    socket: UdpSocket,
    wildcard: bool,
    /// Each packet tells to which address it came. Only the sockets for all addresses ask.
    inbox: Option<Inbox>,
    loopback: bool,
    pub drop: bool,
    pub sent: u64,
    pub received: u64,
    pub failed: u64,
    /// When it was opened, on the daemon's clock.
    pub since: f64,
}

#[derive(Default)]
pub(super) struct Counts {
    pub dropped: u64,
    pub ignored: u64,
    pub received: u64,
    pub sent: u64,
    pub failed: u64,
    pub wakeups: u64,
}

pub(super) struct Net {
    pub ports: Vec<Port>,
    /// Which addresses to open. The last rule that fits decides.
    pub rules: Vec<(Listen, Interfaces)>,
    /// -L: names with a colon stand for further addresses of an interface.
    pub plain: bool,
    /// -4 or -6: the only kind of address in use.
    pub only: Option<bool>,
    pub dscp: i32,
    /// This program may not have port 123. It asks from any other, and
    /// nobody can ask it.
    pub client: bool,
    next: usize,
    /// The address from which this host would send to another one.
    pub probe: Box<dyn Fn(SocketAddr) -> Option<IpAddr>>,
    /// The addresses that could not be opened, so that this is told once.
    refused: Vec<SocketAddr>,
    pub counts: Counts,
}

pub(super) struct Arrival {
    pub port: usize,
    pub from: SocketAddr,
    /// The address here that it came to, if the socket is for several.
    pub local: Option<IpAddr>,
    pub bytes: Vec<u8>,
    /// When it came, on the system clock and on one that nothing sets.
    pub at: Stamp,
    pub when: Instant,
}

impl Net {
    pub fn new() -> Self {
        Self {
            ports: Vec::new(),
            rules: Vec::new(),
            plain: false,
            only: None,
            dscp: 46,
            client: false,
            next: 0,
            probe: Box::new(own_address),
            refused: Vec::new(),
            counts: Counts::default(),
        }
    }

    fn wanted(&self, name: &std::ffi::OsStr, address: IpAddr, loopback: bool) -> Listen {
        if self.plain && name.as_encoded_bytes().contains(&b':') {
            return Listen::Ignore;
        }
        let fits = |rule: &Interfaces| match rule {
            Interfaces::All => !loopback,
            Interfaces::V4 => address.is_ipv4(),
            Interfaces::V6 => address.is_ipv6(),
            Interfaces::Wildcard => false,
            Interfaces::Name(wanted) => wanted == name,
            Interfaces::Net(ip, len) => {
                let net = |ip| bu_inet::Cidr::new(ip, *len).map(bu_inet::Cidr::network);
                ip.is_ipv4() == address.is_ipv4() && net(*ip) == net(address)
            }
        };
        let rule = self.rules.iter().rev().find(|(_, rule)| fits(rule));
        // With a list, only what is on it is opened, and this host itself.
        rule.map_or(
            if self.rules.is_empty() || loopback { Listen::Listen } else { Listen::Ignore },
            |(action, _)| *action,
        )
    }
    fn wildcard(&self, v4: bool) -> Listen {
        let rule = self.rules.iter().rev().find(|(_, rule)| match rule {
            Interfaces::V4 => v4,
            Interfaces::V6 => !v4,
            Interfaces::Wildcard => true,
            _ => false,
        });
        rule.map_or(Listen::Drop, |(action, _)| *action)
    }

    /// Open the sockets for all addresses, and then those for each one. An
    /// error means that another program keeps the time here.
    pub fn open(&mut self, now: f64, log: &mut Log) -> io::Result<()> {
        for v4 in [false, true] {
            if self.only.is_some_and(|only| only != v4) {
                continue;
            }
            let action = self.wildcard(v4);
            if action == Listen::Ignore {
                continue;
            }
            let ip: IpAddr =
                if v4 { Ipv4Addr::UNSPECIFIED.into() } else { Ipv6Addr::UNSPECIFIED.into() };
            let name = if v4 { "v4wildcard" } else { "v6wildcard" };
            let address = SocketAddr::new(ip, PORT);
            // Without the option to share the port, this fails when anyone
            // else has it.
            let (address, socket) = match bind(address, false) {
                Ok(socket) => (address, socket),
                Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                    self.client = true;
                    (SocketAddr::new(ip, 0), bind(SocketAddr::new(ip, 0), false)?)
                }
                Err(e) if e.kind() == io::ErrorKind::AddrInUse => {
                    return Err(io::Error::other(format!(
                        "unable to bind to wildcard address {ip} - another process may be running: \
                         Address already in use"
                    )));
                }
                // This host has no such addresses.
                Err(e) if !v4 => {
                    log.debug(1, || format!("no IPv6: {e}"));
                    continue;
                }
                Err(e) => return Err(e),
            };
            let _ = socket::set(socket.as_fd(), Setting::ReuseAddress, 1);
            self.add(name.into(), address, socket, (true, false), action == Listen::Drop, now, log);
        }
        if self.client {
            log.error(&format!(
                "port {PORT}: Permission denied; asking from another port, and answering nobody"
            ));
            self.ports.iter_mut().for_each(|port| port.drop = false);
            return Ok(());
        }
        self.scan(now, log);
        Ok(())
    }

    pub fn add(
        &mut self,
        name: String,
        address: SocketAddr,
        socket: UdpSocket,
        (wildcard, loopback): (bool, bool),
        drop: bool,
        since: f64,
        log: &mut Log,
    ) {
        let class = if address.is_ipv4() { Setting::TypeOfService } else { Setting::TrafficClass };
        let _ = socket::set(socket.as_fd(), class, self.dscp << 2);
        let number = self.next;
        self.next += 1;
        let tells = wildcard && udp::tell_local(&socket, address.is_ipv6()).is_ok();
        if !self.client {
            let how = if drop { "Listen and drop" } else { "Listen normally" };
            log.say("IO", &format!("{how} on {number} {name} {address}"));
        }
        self.ports.push(Port {
            number,
            name,
            address,
            socket,
            wildcard,
            inbox: tells.then(|| Inbox::new(LARGEST)),
            loopback,
            drop,
            sent: 0,
            received: 0,
            failed: 0,
            since,
        });
    }

    /// Follow the addresses of this host as they come and go. True when that
    /// changed anything.
    pub fn scan(&mut self, now: f64, log: &mut Log) -> bool {
        if self.client {
            return false;
        }
        let Ok(found) = bu_sys::network_interfaces() else { return false };
        let mut addresses = Vec::new();
        for item in found.iter().filter(|i| i.up) {
            let only = self.only.is_none_or(|v4| v4 == item.address.is_ipv4());
            let loopback = item.loopback || item.address.is_loopback();
            let action = self.wanted(&item.name, item.address, loopback);
            if !only || action == Listen::Ignore || !crate::config::unicast(item.address) {
                continue;
            }
            // Addresses of one link alone need its number.
            let scope = match item.address {
                IpAddr::V6(ip) if ip.is_unicast_link_local() => {
                    bu_sys::icmp6::interface_index(item.name.as_encoded_bytes()).unwrap_or(0)
                }
                _ => 0,
            };
            let address = match item.address {
                IpAddr::V6(ip) => SocketAddrV6::new(ip, PORT, 0, scope).into(),
                IpAddr::V4(_) => SocketAddr::new(item.address, PORT),
            };
            addresses.push((address, item, action, loopback));
        }
        let before = self.ports.len();
        self.ports.retain(|port| {
            let stays = port.wildcard || addresses.iter().any(|(a, ..)| *a == port.address);
            if !stays {
                log.say("IO", &format!("Deleting {} {}, {}", port.number, port.name, port.address));
            }
            stays
        });
        let mut changed = self.ports.len() != before;
        let aliases = found.iter().any(|i| i.name.as_encoded_bytes().contains(&b':'));
        self.refused.retain(|old| addresses.iter().any(|(a, ..)| a == old));
        for (address, item, action, loopback) in addresses {
            if let Some(port) = self.ports.iter_mut().find(|port| port.address == address) {
                port.drop = action == Listen::Drop;
                continue;
            }
            match bind(address, true) {
                Ok(socket) => {
                    let name = item.name.to_string_lossy().into_owned();
                    self.refused.retain(|old| *old != address);
                    let drop = action == Listen::Drop;
                    self.add(name, address, socket, (false, loopback), drop, now, log);
                    changed = true;
                }
                Err(e) if !self.refused.contains(&address) => {
                    self.refused.push(address);
                    if !self.share(address.is_ipv4(), aliases, log) {
                        let reason = bu_diag::file_error(&e);
                        log.say("IO", &format!("cannot listen on {address}: {reason}"));
                    }
                }
                Err(_) => {}
            }
        }
        changed
    }
    /// Some systems do not give one port to a socket for all addresses and to
    /// another for one. There the first serves for both, as long as no rule
    /// says which addresses are open: nothing tells which one a packet was
    /// for.
    fn share(&mut self, v4: bool, aliases: bool, log: &mut Log) -> bool {
        if !self.rules.is_empty() || self.plain && aliases {
            return false;
        }
        let port = self.ports.iter_mut().find(|p| p.wildcard && p.address.is_ipv4() == v4);
        let Some(port) = port else { return false };
        if std::mem::replace(&mut port.drop, false) {
            let (number, name, address) = (port.number, &port.name, port.address);
            log.say("IO", &format!("Listen normally on {number} {name} {address}"));
        }
        true
    }

    /// The socket that reaches a host, and the address that the host sees.
    pub fn route(&self, to: SocketAddr) -> Option<(usize, SocketAddr)> {
        let own = (self.probe)(to)?;
        let index = |test: &dyn Fn(&Port) -> bool| self.ports.iter().position(|p| !p.drop && test(p));
        let exact = index(&|p| p.address.ip() == own);
        let shared = || index(&|p| p.wildcard && p.address.is_ipv4() == to.is_ipv4());
        let index = exact.or_else(shared)?;
        Some((index, SocketAddr::new(own, self.ports[index].address.port())))
    }

    /// Send a packet, from the address here if there is one. An answer has to come from
    /// the address that was asked.
    pub fn send(&mut self, port: usize, to: SocketAddr, from: Option<IpAddr>, bytes: &[u8]) -> bool {
        let port = &mut self.ports[port];
        let done = match from {
            Some(_) => {
                udp::send(&port.socket, (to, from), &[bytes.to_vec()], false).is_ok_and(|n| n == 1)
            }
            None => port.socket.send_to(bytes, to).is_ok(),
        };
        let (one, all) = match done {
            true => (&mut port.sent, &mut self.counts.sent),
            false => (&mut port.failed, &mut self.counts.failed),
        };
        *one += 1;
        *all += 1;
        done
    }

    /// Wait for packets, at most so long. A signal ends the wait too.
    pub fn receive(&mut self, wait: Duration) -> io::Result<Vec<Arrival>> {
        let fds: Vec<BorrowedFd<'_>> = self.ports.iter().map(|p| p.socket.as_fd()).collect();
        let wait = wait.as_nanos().div_ceil(1_000_000) as i32;
        let ready = match bu_sys::terminal::poll_inputs(&fds, wait) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => return Ok(Vec::new()),
            r => r?,
        };
        self.counts.wakeups += 1;
        let mut out = Vec::new();
        let mut buffer = [0; LARGEST];
        let mut one = (0, SocketAddr::from(([0; 4], 0)));
        for (index, port) in self.ports.iter_mut().enumerate() {
            if !ready[index] {
                continue;
            }
            for _ in 0..TURN {
                // An error here is one that a packet sent earlier caused.
                let came = match &mut port.inbox {
                    Some(inbox) => inbox.receive(&port.socket),
                    None => port.socket.recv_from(&mut buffer).map(|(size, from)| {
                        one = (size, from);
                        1
                    }),
                };
                let Ok(came) = came else { break };
                let (at, when) = (Stamp::now(), Instant::now());
                if port.drop {
                    self.counts.ignored += came as u64;
                    continue;
                }
                port.received += came as u64;
                self.counts.received += came as u64;
                for n in 0..came {
                    let (bytes, from, local) = match &mut port.inbox {
                        Some(inbox) => inbox.get(n),
                        None => (&mut buffer[..one.0], one.1, None),
                    };
                    out.push(Arrival { port: index, from, local, bytes: bytes.to_vec(), at, when });
                }
            }
        }
        Ok(out)
    }

    /// The ways out of this host: its own addresses, and those from which it would send to the
    /// rest of the world. Nothing is sent to the two addresses here, which are for documents.
    pub fn paths(&self) -> Vec<(bool, IpAddr)> {
        let near = |ip: &IpAddr| match ip {
            IpAddr::V4(ip) => ip.is_loopback() || ip.is_link_local(),
            IpAddr::V6(ip) => ip.is_loopback() || ip.is_unicast_link_local(),
        };
        let world = [[192, 0, 2, 1].into(), Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 1).into()];
        let world = world.into_iter().filter_map(|ip| (self.probe)(SocketAddr::new(ip, PORT)));
        let all = self.own().map(|ip| (false, ip)).chain(world.map(|ip| (true, ip)));
        all.filter(|(_, ip)| !near(ip)).collect()
    }
    /// Whether a packet can come to this address of this host.
    pub fn has(&self, ip: IpAddr) -> bool {
        let is_open = |p: &Port| p.wildcard && !p.drop && p.address.is_ipv4() == ip.is_ipv4();
        self.own().any(|own| own == ip)
            || self.ports.iter().any(is_open)
                && bu_sys::network_interfaces().is_ok_and(|all| all.iter().any(|i| i.address == ip))
    }
    /// The addresses that are listened on.
    pub fn own(&self) -> impl Iterator<Item = IpAddr> + '_ {
        self.ports.iter().filter(|p| !p.wildcard).map(|p| p.address.ip())
    }
}
impl Port {
    pub fn is_loopback(&self) -> bool {
        self.loopback
    }
    pub fn is_wildcard(&self) -> bool {
        self.wildcard
    }
}

fn bind(address: SocketAddr, reuse: bool) -> io::Result<UdpSocket> {
    let fd = socket::create(address, Kind::Datagram)?;
    if address.is_ipv6() {
        // IPv4 has sockets of its own.
        let _ = socket::set(fd.as_fd(), Setting::OnlySix, 1);
    }
    if reuse {
        socket::set(fd.as_fd(), Setting::ReuseAddress, 1)?;
    }
    socket::set_local(fd.as_fd(), address)?;
    let socket = UdpSocket::from(fd);
    socket.set_nonblocking(true)?;
    Ok(socket)
}

/// The address from which this host would send to another one.
pub(super) fn own_address(to: SocketAddr) -> Option<IpAddr> {
    let any: IpAddr =
        if to.is_ipv4() { Ipv4Addr::UNSPECIFIED.into() } else { Ipv6Addr::UNSPECIFIED.into() };
    let probe = UdpSocket::bind((any, 0)).ok()?;
    probe.connect(to).ok()?;
    probe.local_addr().ok().map(|a| a.ip())
}

#[cfg(test)]
mod tests {
    use super::{IpAddr, Net};
    use crate::config::{interfaces, Listen as Rule};

    #[test]
    fn interface_rules() {
        let wanted = |rules: &[(Rule, &str)], name: &str, ip: &str| {
            let mut net = Net::new();
            net.rules =
                rules.iter().map(|(a, w)| (*a, interfaces(w.as_bytes()).unwrap())).collect();
            let ip: IpAddr = ip.parse().unwrap();
            net.wanted(name.as_ref(), ip, ip.is_loopback())
        };
        use Rule::*;
        assert_eq!(wanted(&[], "eth0", "192.0.2.1"), Listen);
        // One rule makes the list closed, but for this host itself.
        assert_eq!(wanted(&[(Listen, "eth1")], "eth0", "192.0.2.1"), Ignore);
        assert_eq!(wanted(&[(Ignore, "all")], "lo", "127.0.0.1"), Listen);
        assert_eq!(wanted(&[(Ignore, "ipv4")], "lo", "127.0.0.1"), Ignore);
        let rules = [(Listen, "all"), (Ignore, "192.0.2.0/28"), (Drop, "eth0")];
        assert_eq!(wanted(&rules[..2], "eth0", "192.0.2.1"), Ignore);
        assert_eq!(wanted(&rules[..2], "eth0", "192.0.2.17"), Listen);
        assert_eq!(wanted(&rules, "eth0", "192.0.2.1"), Drop);
    }
}
