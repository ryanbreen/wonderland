//! Names of addresses and ports, and tables that more than one protocol reads.
use super::{link, name_of, Show};
use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
};

/// Asks for the name of an address, and remembers it.
type Asker = Box<dyn FnMut(IpAddr) -> Option<Vec<u8>>>;

/// Where names come from.
#[derive(Default)]
pub struct Lookup {
    ports: Option<Ports>,
    pub(super) interfaces: HashMap<u32, Vec<u8>>,
    resolver: Option<Asker>,
    ethers: Option<HashMap<Vec<u8>, Vec<u8>>>,
}
#[derive(Default)]
struct Ports {
    tcp: HashMap<u16, Vec<u8>>,
    udp: HashMap<u16, Vec<u8>>,
}

impl Lookup {
    pub fn new(resolver: impl FnMut(IpAddr) -> Option<Vec<u8>> + 'static) -> Self {
        Lookup {
            resolver: Some(Box::new(resolver)),
            ..Self::default()
        }
    }
}

impl Ports {
    fn read(text: &[u8]) -> Self {
        let mut ports = Ports::default();
        for line in text.split(|b| *b == b'\n') {
            let mut words = bu_inet::fields(line);
            let (Some(name), Some(port)) = (words.next(), words.next()) else {
                continue;
            };
            let Some(slash) = port.iter().position(|b| *b == b'/') else {
                continue;
            };
            let Some(number) = std::str::from_utf8(&port[..slash])
                .ok()
                .and_then(|n| n.parse().ok())
            else {
                continue;
            };
            let table = match &port[slash + 1..] {
                b"tcp" => &mut ports.tcp,
                b"udp" => &mut ports.udp,
                _ => continue,
            };
            table.entry(number).or_insert_with(|| name.to_vec());
        }
        ports
    }
}

/// The lines of `/etc/ethers`: an address and its name.
fn ethers(text: &[u8]) -> HashMap<Vec<u8>, Vec<u8>> {
    let mut names = HashMap::new();
    for line in text.split(|b| *b == b'\n') {
        let mut words = bu_inet::fields(line);
        let (Some(address), Some(name)) = (words.next(), words.next()) else {
            continue;
        };
        let Ok(address) = std::str::from_utf8(address) else {
            continue;
        };
        let bytes: Option<Vec<u8>> = address
            .split(':')
            .map(|part| u8::from_str_radix(part, 16).ok())
            .collect();
        if let Some(bytes) = bytes.filter(|bytes| bytes.len() == 6) {
            names.entry(bytes).or_insert_with(|| name.to_vec());
        }
    }
    names
}

impl Show {
    pub fn address(&mut self, ip: IpAddr) {
        if self.opt.numeric > 0 {
            return self.numbers(ip);
        }
        match self.lookup.resolver.as_mut().and_then(|ask| ask(ip)) {
            Some(name) if self.opt.no_domain => {
                let end = name.iter().position(|b| *b == b'.').unwrap_or(name.len());
                self.o.b(&name[..end]);
            }
            Some(name) => self.o.b(&name),
            None => self.numbers(ip),
        }
    }
    fn numbers(&mut self, ip: IpAddr) {
        match ip {
            IpAddr::V4(ip) => self.o.ip4(ip.octets()),
            IpAddr::V6(ip) => self.o.ip6(&ip.octets()),
        }
    }
    pub(super) fn ip4(&mut self, address: [u8; 4]) {
        let foreign = |[near, mask]: [u32; 2]| u32::from_be_bytes(address) & mask != near & mask;
        if self.opt.numeric > 0 || self.opt.near.is_some_and(foreign) {
            return self.o.ip4(address);
        }
        self.address(Ipv4Addr::from(address).into());
    }
    pub(super) fn ip6(&mut self, address: [u8; 16]) {
        if self.opt.numeric > 0 {
            return self.o.ip6(&address);
        }
        self.address(Ipv6Addr::from(address).into());
    }
    /// A hardware address, as the name that `/etc/ethers` has or with who gave it out.
    pub(super) fn mac(&mut self, address: &[u8]) {
        if self.opt.numeric > 0 || address.len() != 6 {
            return self.o.colons(address);
        }
        let read = || ethers(&bu_inet::config("/etc/ethers").unwrap_or_default());
        if address == [255; 6] {
            return self.o.s("Broadcast");
        }
        if let Some(name) = self.lookup.ethers.get_or_insert_with(read).get(address) {
            return self.o.b(name);
        }
        self.o.colons(address);
        let oui = u32::from_be_bytes([0, address[0], address[1], address[2]]);
        say!(
            self,
            " (oui {})",
            name_of(link::OUIS, oui).unwrap_or("Unknown")
        );
    }
    pub(super) fn protocol(&mut self, number: u8) {
        match name_of(PROTOCOL_NAMES, number.into()) {
            Some(name) if self.opt.numeric == 0 => self.o.s(name),
            _ => say!(self, "ip-proto-{number}"),
        }
    }
    pub(super) fn port(&mut self, tcp: bool, port: u16) {
        if self.opt.numeric == 0 {
            let read = || Ports::read(&bu_inet::config("/etc/services").unwrap_or_default());
            let ports = self.lookup.ports.get_or_insert_with(read);
            if let Some(name) = if tcp { &ports.tcp } else { &ports.udp }.get(&port) {
                return self.o.b(name);
            }
        }
        self.o.dec(port);
    }
}

/// What an Ethernet type is called.
pub const ETHERTYPES: &[(u32, &str)] = &[
    (0x0800, "IPv4"),
    (0x86dd, "IPv6"),
    (0x0806, "ARP"),
    (0x8100, "802.1Q"),
    (0x0600, "NS"),
    (0x0707, "GeoNet (old)"),
    (0x1000, "Trail"),
    (0x1111, "CALM FAST"),
    (0x6001, "MOP DL"),
    (0x6002, "MOP RC"),
    (0x6003, "DN"),
    (0x6004, "LAT"),
    (0x6007, "SCA"),
    (0x6558, "TEB"),
    (0x8035, "Reverse ARP"),
    (0x8038, "Lanbridge"),
    (0x803c, "DEC DNS"),
    (0x803e, "DEC DTS"),
    (0x805b, "VEXP"),
    (0x805c, "VPROD"),
    (0x809b, "Appletalk"),
    (0x80f3, "Appletalk ARP"),
    (0x8137, "IPX"),
    (0x8808, "MPCP"),
    (0x8809, "Slow Protocols"),
    (0x880b, "PPP"),
    (0x8847, "MPLS unicast"),
    (0x8848, "MPLS multicast"),
    (0x8863, "PPPoE D"),
    (0x8864, "PPPoE S"),
    (0x886f, "MS NLB heartbeat"),
    (0x888e, "EAPOL"),
    (0x8899, "Realtek protocols"),
    (0x88a2, "AoE"),
    (0x88a8, "802.1Q-QinQ"),
    (0x88ca, "TIPC"),
    (0x88cc, "LLDP"),
    (0x88e5, "802.1AE MACsec"),
    (0x88f7, "PTP"),
    (0x8902, "CFM"),
    (0x893a, "IEEE1905.1"),
    (0x8947, "GeoNet"),
    (0x894f, "NSH"),
    (0x9000, "Loopback"),
    (0x9100, "802.1Q-9100"),
    (0x9200, "802.1Q-9200"),
    (0xabcd, "CFM (old)"),
];

/// What the protocol of an IP packet is called.
pub const PROTOCOLS: &[(u32, &str)] = &[
    (0, "Options"),
    (1, "ICMP"),
    (2, "IGMP"),
    (4, "IPIP"),
    (6, "TCP"),
    (8, "EGP"),
    (9, "IGRP"),
    (17, "UDP"),
    (33, "DCCP"),
    (41, "IPv6"),
    (43, "Routing"),
    (44, "Fragment"),
    (46, "RSVP"),
    (47, "GRE"),
    (50, "ESP"),
    (51, "AH"),
    (55, "Mobile IP"),
    (58, "ICMPv6"),
    (62, "Mobile IP (old)"),
    (88, "EIGRP"),
    (89, "OSPF"),
    (103, "PIM"),
    (108, "Compressed IP"),
    (112, "VRRP"),
    (113, "PGM"),
    (132, "SCTP"),
    (135, "Mobility"),
    (143, "Ethernet"),
];
/// The number of each protocol in an IP packet, by the name that IANA has for it.
pub const PROTOCOL_NAMES: &[(u32, &str)] = &[
    (0, "hopopt"),
    (1, "icmp"),
    (2, "igmp"),
    (3, "ggp"),
    (4, "ipencap"),
    (5, "st"),
    (6, "tcp"),
    (7, "cbt"),
    (8, "egp"),
    (9, "igp"),
    (10, "bbn-rcc-mon"),
    (11, "nvp-ii"),
    (12, "pup"),
    (13, "argus"),
    (14, "emcon"),
    (15, "xnet"),
    (16, "chaos"),
    (17, "udp"),
    (18, "mux"),
    (19, "dcn-meas"),
    (20, "hmp"),
    (21, "prm"),
    (22, "xns-idp"),
    (23, "trunk-1"),
    (24, "trunk-2"),
    (25, "leaf-1"),
    (26, "leaf-2"),
    (27, "rdp"),
    (28, "irtp"),
    (29, "iso-tp4"),
    (30, "netblt"),
    (31, "mfe-nsp"),
    (32, "merit-inp"),
    (33, "dccp"),
    (34, "3pc"),
    (35, "idpr"),
    (36, "xtp"),
    (37, "ddp"),
    (38, "idpr-cmtp"),
    (39, "tp++"),
    (40, "il"),
    (41, "ipv6"),
    (42, "sdrp"),
    (43, "ipv6-route"),
    (44, "ipv6-frag"),
    (45, "idrp"),
    (46, "rsvp"),
    (47, "gre"),
    (48, "dsr"),
    (49, "bna"),
    (50, "esp"),
    (51, "ah"),
    (52, "i-nlsp"),
    (53, "swipe"),
    (54, "narp"),
    (55, "mobile"),
    (56, "tlsp"),
    (57, "skip"),
    (58, "ipv6-icmp"),
    (59, "ipv6-nonxt"),
    (60, "ipv6-opts"),
    (62, "cftp"),
    (64, "sat-expak"),
    (65, "kryptolan"),
    (66, "rvd"),
    (67, "ippc"),
    (69, "sat-mon"),
    (70, "visa"),
    (71, "ipcv"),
    (72, "cpnx"),
    (73, "rspf"),
    (74, "wsn"),
    (75, "pvp"),
    (76, "br-sat-mon"),
    (77, "sun-nd"),
    (78, "wb-mon"),
    (79, "wb-expak"),
    (80, "iso-ip"),
    (81, "vmtp"),
    (82, "secure-vmtp"),
    (83, "vines"),
    (84, "ttp"),
    (85, "nsfnet-igp"),
    (86, "dgp"),
    (87, "tcf"),
    (88, "eigrp"),
    (89, "ospf"),
    (90, "sprite-rpc"),
    (91, "larp"),
    (92, "mtp"),
    (93, "ax.25"),
    (94, "ipip"),
    (95, "micp"),
    (96, "scc-sp"),
    (97, "etherip"),
    (98, "encap"),
    (100, "gmtp"),
    (101, "ifmp"),
    (102, "pnni"),
    (103, "pim"),
    (104, "aris"),
    (105, "scps"),
    (106, "qnx"),
    (107, "a/n"),
    (108, "ipcomp"),
    (109, "snp"),
    (110, "compaq-peer"),
    (111, "ipx-in-ip"),
    (112, "vrrp"),
    (113, "pgm"),
    (115, "l2tp"),
    (116, "ddx"),
    (117, "iatp"),
    (118, "stp"),
    (119, "srp"),
    (120, "uti"),
    (121, "smp"),
    (122, "sm"),
    (123, "ptp"),
    (124, "isis"),
    (125, "fire"),
    (126, "crtp"),
    (127, "crudp"),
    (128, "sscopmce"),
    (129, "iplt"),
    (130, "sps"),
    (131, "pipe"),
    (132, "sctp"),
    (133, "fc"),
    (134, "rsvp-e2e-ignore"),
    (135, "mobility-header"),
    (136, "udplite"),
    (137, "mpls-in-ip"),
    (138, "manet"),
    (139, "hip"),
    (140, "shim6"),
    (141, "wesp"),
    (142, "rohc"),
    (253, "exptest-253"),
    (254, "exptest-254"),
    (255, "reserved"),
];
