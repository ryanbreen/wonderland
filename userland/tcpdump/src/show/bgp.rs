//! BGP, by which networks tell each other what they reach (RFC 4271). Its capabilities are of
//! RFC 5492, 2918, 4724, 6793, and 7911, its attributes of RFC 1997, 4360, 4456, 4760, 6368,
//! 6514, 7311, 8092, and 9012, and the routes of other kinds of RFC 4364, 4684, 4761, 6037,
//! 6514, 6624, and 8277.
use super::*;

const MESSAGES: &[(u32, &str)] = &[
    (1, "Open"),
    (2, "Update"),
    (3, "Notification"),
    (4, "Keepalive"),
    (5, "Route Refresh"),
];
const OPTIONS: &[(u32, &str)] = &[
    (1, "Authentication Information"),
    (2, "Capabilities Advertisement"),
];
const CAPABILITIES: &[(u32, &str)] = &[
    (1, "Multiprotocol Extensions"),
    (2, "Route Refresh"),
    (3, "Cooperative Route Filtering"),
    (4, "Multiple Routes to a Destination"),
    (5, "Extended Next Hop Encoding"),
    (8, "Multiple Labels"),
    (64, "Graceful Restart"),
    (65, "32-Bit AS Number"),
    (67, "Dynamic Capability"),
    (68, "Multisession BGP"),
    (69, "Multiple Paths"),
    (70, "Enhanced Route Refresh"),
    (71, "Long-lived Graceful Restart"),
    (128, "Route Refresh (Cisco)"),
];
const FAMILIES: &[(u32, &str)] = &[
    (0, "Reserved"),
    (1, "IPv4"),
    (2, "IPv6"),
    (3, "NSAP"),
    (4, "HDLC"),
    (5, "BBN 1822"),
    (6, "802"),
    (7, "E.163"),
    (8, "E.164"),
    (9, "F.69"),
    (10, "X.121"),
    (11, "Novell IPX"),
    (12, "Appletalk"),
    (13, "Decnet IV"),
    (14, "Banyan Vines"),
    (15, "E.164 with NSAP subaddress"),
    (25, "VPLS"),
    (196, "Layer-2 VPN"),
];
const SUBSEQUENT: &[(u32, &str)] = &[
    (0, "Reserved"),
    (1, "Unicast"),
    (2, "Multicast"),
    (3, "Unicast+Multicast"),
    (4, "labeled Unicast"),
    (5, "Multicast VPN"),
    (64, "Tunnel"),
    (65, "VPLS"),
    (66, "MDT"),
    (70, "EVPN"),
    (128, "labeled VPN Unicast"),
    (129, "labeled VPN Multicast"),
    (130, "labeled VPN Unicast+Multicast"),
    (132, "Route Target Routing Information"),
];
/// The errors of a notification, with what is written between them and the closer reason.
const ERRORS: &[(&str, &[(u32, &str)])] = &[
    (
        "Message Header Error",
        &[
            (1, "Connection Not Synchronized"),
            (2, "Bad Message Length"),
            (3, "Bad Message Type"),
        ],
    ),
    (
        "OPEN Message Error",
        &[
            (1, "Unsupported Version Number"),
            (2, "Bad Peer AS"),
            (3, "Bad BGP Identifier"),
            (4, "Unsupported Optional Parameter"),
            (5, "Authentication Failure"),
            (6, "Unacceptable Hold Time"),
            (7, "Capability Message Error"),
        ],
    ),
    (
        "UPDATE Message Error",
        &[
            (1, "Malformed Attribute List"),
            (2, "Unrecognized Well-known Attribute"),
            (3, "Missing Well-known Attribute"),
            (4, "Attribute Flags Error"),
            (5, "Attribute Length Error"),
            (6, "Invalid ORIGIN Attribute"),
            (7, "AS Routing Loop"),
            (8, "Invalid NEXT_HOP Attribute"),
            (9, "Optional Attribute Error"),
            (10, "Invalid Network Field"),
            (11, "Malformed AS_PATH"),
        ],
    ),
    ("Hold Timer Expired", &[]),
    (
        "Finite State Machine Error",
        &[
            (0, "Unspecified Error"),
            (1, "In OpenSent State"),
            (2, "In OpenConfirm State"),
            (3, "In Established State"),
        ],
    ),
    (
        "Cease",
        &[
            (1, "Maximum Number of Prefixes Reached"),
            (2, "Administrative Shutdown"),
            (3, "Peer Unconfigured"),
            (4, "Administrative Reset"),
            (5, "Connection Rejected"),
            (6, "Other Configuration Change"),
            (7, "Connection Collision Resolution"),
        ],
    ),
    (
        "Capability Message Error",
        &[
            (1, "Invalid Action Value"),
            (2, "Invalid Capability Length"),
            (3, "Malformed Capability Value"),
        ],
    ),
];
const ATTRIBUTES: &[(u32, &str)] = &[
    (1, "Origin"),
    (2, "AS Path"),
    (3, "Next Hop"),
    (4, "Multi Exit Discriminator"),
    (5, "Local Preference"),
    (6, "Atomic Aggregate"),
    (7, "Aggregator"),
    (8, "Community"),
    (9, "Originator ID"),
    (10, "Cluster List"),
    (11, "DPA"),
    (12, "Advertisers"),
    (13, "RCID Path / Cluster ID"),
    (14, "Multi-Protocol Reach NLRI"),
    (15, "Multi-Protocol Unreach NLRI"),
    (16, "Extended Community"),
    (17, "AS4 Path"),
    (18, "Aggregator4"),
    (22, "PMSI Tunnel"),
    (23, "Tunnel Encapsulation"),
    (24, "Traffic Engineering"),
    (25, "IPv6 Extended Community"),
    (26, "Accumulated IGP Metric"),
    (27, "PE Distinguisher Label"),
    (28, "Entropy Label"),
    (32, "Large Community"),
    (128, "Attribute Set"),
    (255, "Reserved for development"),
];
const COMMUNITIES: &[(u32, &str)] = &[
    (0xffff_ff01, " NO_EXPORT"),
    (0xffff_ff02, " NO_ADVERTISE"),
    (0xffff_ff03, " NO_EXPORT_SUBCONFED"),
];
const EXTENDED: &[(u32, &str)] = &[
    (0x0002, "target"),
    (0x0003, "origin"),
    (0x0005, "ospf-domain"),
    (0x0009, "source-AS"),
    (0x000a, "l2vpn-id"),
    (0x0102, "target"),
    (0x0103, "origin"),
    (0x0105, "ospf-domain"),
    (0x0107, "ospf-router-id"),
    (0x010b, "vrf-route-import"),
    (0x0202, "target"),
    (0x0203, "origin"),
    (0x0205, "ospf-domain"),
    (0x0306, "ospf-route-type"),
    (0x030c, "encapsulation"),
    (0x4004, "link-BW"),
    (0x8000, "ospf-route-type"),
    (0x8001, "ospf-router-id"),
    (0x8005, "ospf-domain"),
    (0x800a, "layer2-info"),
    (0x8800, "eigrp-general-route (flag, tag)"),
    (0x8801, "eigrp-route-metric (AS, delay)"),
    (
        0x8802,
        "eigrp-route-metric (reliability, nexthop, bandwidth)",
    ),
    (0x8803, "eigrp-route-metric (load, MTU)"),
    (0x8804, "eigrp-external-route (remote-AS, remote-ID)"),
    (0x8805, "eigrp-external-route (remote-proto, remote-metric)"),
    (0xf10a, "l2vpn-id"),
];
const TUNNELS: &[(u32, &str)] = &[
    (1, "L2TPv3 over IP"),
    (2, "GRE"),
    (3, "Transmit Tunnel"),
    (4, "IPsec"),
    (5, "IP in IP with IPsec"),
    (6, "MPLS in IP with IPsec"),
    (7, "IP in IP"),
    (8, "VXLAN"),
    (9, "NVGRE"),
    (10, "MPLS"),
    (11, "MPLS in GRE"),
    (12, "VXLAN GPE"),
    (13, "MPLS in UDP"),
    (14, "IPv6"),
    (15, "SR TE"),
    (16, "Bare"),
    (17, "SR"),
];
const LAYER_2: &[(u32, &str)] = &[
    (0, "Reserved"),
    (1, "Frame Relay"),
    (2, "ATM AAL5 SDU VCC transport"),
    (3, "ATM transparent cell transport"),
    (4, "Ethernet (VLAN) Tagged Mode"),
    (5, "Ethernet Raw Mode"),
    (6, "Cisco HDLC"),
    (7, "PPP"),
    (8, "SONET/SDH Circuit Emulation Service over MPLS"),
    (9, "ATM n-to-one VCC cell transport"),
    (10, "ATM n-to-one VPC cell transport"),
    (11, "IP layer 2 transport"),
    (15, "Frame Relay Port mode"),
    (17, "Structure-agnostic E1 over packet"),
    (18, "Structure-agnostic T1 (DS1) over packet"),
    (19, "VPLS"),
    (20, "Structure-agnostic T3 (DS3) over packet"),
    (21, "Nx64kbit/s Basic Service using Structure-aware"),
    (25, "Frame Relay DLCI"),
];
const AREAS: &[(u32, &str)] = &[
    (1, "Router"),
    (2, "Network"),
    (3, "Summary"),
    (5, "External"),
    (7, "NSSA External"),
];
const PMSI: &[(u32, &str)] = &[
    (1, "RSVP-TE P2MP LSP"),
    (2, "LDP P2MP LSP"),
    (3, "PIM-SSM Tree"),
    (4, "PIM-SM Tree"),
    (5, "PIM-Bidir Tree"),
    (6, "Ingress Replication"),
    (7, "LDP MP2MP LSP"),
];
const MULTICAST: &[(u32, &str)] = &[
    (1, "Intra-AS I-PMSI"),
    (2, "Inter-AS I-PMSI"),
    (3, "S-PMSI"),
    (4, "Intra-AS Segment-Leaf"),
    (5, "Source-Active"),
    (6, "Shared Tree Join"),
    (7, "Source Tree Join"),
];

/// Every message begins with 16 of these.
const MARKER: u8 = 0xff;
const HEAD: usize = 19;
/// The addresses that a route can have.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Address {
    Four,
    Six,
    Osi,
}
impl Address {
    fn of(family: u16) -> Option<Self> {
        Some(match family {
            1 => Address::Four,
            2 => Address::Six,
            3 => Address::Osi,
            _ => return None,
        })
    }
    fn bits(self) -> usize {
        match self {
            Address::Four => 32,
            Address::Six => 128,
            Address::Osi => 160,
        }
    }
}

/// How the routes of a family and its subsequent family are written.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Routes {
    Plain(Address),
    Labeled(Address),
    Private(Address),
    Multicast,
    Trees,
    Targets,
    Layer2,
}
fn routes(family: u16, next: u8) -> Option<Routes> {
    let address = Address::of(family);
    Some(match (address, next) {
        (Some(a), 1..=3) => Routes::Plain(a),
        (Some(a), 4) if a != Address::Osi => Routes::Labeled(a),
        (Some(a), 128..=130) => Routes::Private(a),
        (Some(Address::Four), 5) => Routes::Multicast,
        (Some(Address::Four), 66) => Routes::Trees,
        (Some(Address::Four), 132) => Routes::Targets,
        (None, 65) if family == 25 => Routes::Layer2,
        (None, 128..=130) if family == 196 => Routes::Layer2,
        _ => return None,
    })
}

/// What a list of routes says when it cannot go on.
enum Route {
    /// The route had this many bytes.
    Good(usize),
    Bad,
}

impl Show {
    pub(super) fn bgp(&mut self, p: Part<'_>) -> Done {
        self.proto = "bgp";
        self.o.s(": BGP");
        if self.opt.verbose == 0 {
            return Ok(());
        }
        let (mut at, mut lost) = (0, 0);
        while at < p.d.len() {
            if p.d[at] != MARKER {
                at += 1;
                continue;
            }
            let Some(head) = p.d.get(at..at + HEAD) else {
                if p.d.get(at..at + 16) == Some(&[MARKER; 16]) {
                    return Err(Cut);
                }
                break;
            };
            if head[..16] != [MARKER; 16] {
                at += 1;
                continue;
            }
            if lost != at {
                self.cut();
            }
            let size = p.size(at + 16)?;
            if size < HEAD {
                say!(self, "\nmessage length {size} < {HEAD} (invalid)");
                return Ok(());
            }
            if at + size > p.d.len() {
                self.o.s("\n[|BGP ");
                self.named(MESSAGES, head[18], "Unknown Message Type");
                self.o.c(b']');
                return Ok(());
            }
            self.bgp_message(p.within(at, size))?;
            at += size;
            lost = at;
        }
        Ok(())
    }

    fn bgp_message(&mut self, p: Part<'_>) -> Done {
        let kind = p.u8(18)?;
        self.o.s("\n\t");
        self.named(MESSAGES, kind, "Unknown");
        say!(self, " Message ({kind}), length: {}", p.len);
        match kind {
            1 => self.bgp_open(p)?,
            2 => self.bgp_update(p)?,
            3 => self.bgp_notification(p)?,
            4 => {}
            5 if p.len >= HEAD + 4 => {
                self.o.s("\n\t  ");
                self.bgp_family(p, HEAD, p.u8(HEAD + 3)?)?;
                if self.opt.verbose > 1 {
                    self.dump_under("\n\t  ", p, p.len);
                }
            }
            5 => return Err(Cut),
            _ => {
                say!(self, "\n\t  no Message {kind} decoder");
                self.dump_under("\n\t  ", p, p.len);
            }
        }
        Ok(())
    }

    /// `AFI IPv4 (1), SAFI Unicast (1)`.
    fn bgp_family(&mut self, p: Part<'_>, at: usize, next: u8) -> Done {
        let family = p.u16(at)?;
        self.o.s("AFI ");
        self.named(FAMILIES, family, "Unknown");
        say!(self, " ({family}), SAFI ");
        self.named(SUBSEQUENT, next, "Unknown");
        say!(self, " ({next})");
        Ok(())
    }

    fn bgp_open(&mut self, p: Part<'_>) -> Done {
        if p.len < 29 {
            return Err(Cut);
        }
        p.need(29)?;
        say!(self, "\n\t  Version {}, my AS ", p.u8(19)?);
        self.system(u32::from(p.u16(20)?));
        say!(self, ", Holdtime {}s, ID ", p.u16(22)?);
        self.o.ip4(p.array(24)?);
        let length = usize::from(p.u8(28)?);
        say!(self, "\n\t  Optional parameters, length: {length}");
        let all = p.len - 29;
        let mut at = 0;
        while at < length {
            if at + 2 > all {
                return Err(Cut);
            }
            let (kind, size) = (p.u8(29 + at)?, usize::from(p.u8(30 + at)?));
            say!(self, "\n\t    ");
            if at + 2 + size > length {
                say!(
                    self,
                    " Option {kind}, length: {size}, goes past the end of the options"
                );
                return Ok(());
            }
            self.o.s("Option ");
            self.named(OPTIONS, kind, "Unknown");
            say!(self, " ({kind}), length: {size}");
            if at + 2 + size > all {
                return Err(Cut);
            }
            if kind == 2 {
                self.bgp_capabilities(p.within(31 + at, size))?;
            } else {
                say!(self, "\n\t      no decoder for option {kind}");
            }
            at += 2 + size;
        }
        Ok(())
    }

    fn bgp_capabilities(&mut self, p: Part<'_>) -> Done {
        let mut at = 0;
        while at < p.len {
            if at + 2 > p.len {
                return Err(Cut);
            }
            let (kind, size) = (p.u8(at)?, usize::from(p.u8(at + 1)?));
            say!(self, "\n\t      ");
            self.named(CAPABILITIES, kind, "Unknown");
            say!(self, " ({kind}), length: {size}");
            if !self.bgp_capability(kind, p.within(at + 2, size))? {
                break;
            }
            at += 2 + size;
        }
        Ok(())
    }
    /// `false`: it is too short to go on.
    fn bgp_capability(&mut self, kind: u8, p: Part<'_>) -> Done<bool> {
        let known = match kind {
            1 => 4,
            64 => 2,
            65 => 4,
            _ => 0,
        };
        if p.len < known {
            say!(self, " (too short, < {known})");
            return Ok(false);
        }
        match kind {
            1 => {
                self.o.s("\n\t\t");
                self.bgp_family(p, 0, p.u8(3)?)?;
            }
            64 => {
                let flags = p.u16(0)?;
                self.o.s("\n\t\tRestart Flags: [");
                self.o.s(match flags >> 15 {
                    0 => "none",
                    _ => "R",
                });
                say!(self, "], Restart Time {}s", flags & 0xfff);
                for at in (2..p.len.saturating_sub(3)).step_by(4) {
                    self.o.s("\n\t\t  ");
                    self.bgp_family(p, at, p.u8(at + 2)?)?;
                    self.o.s(", Forwarding state preserved: ");
                    self.o
                        .s(if p.u8(at + 3)? & 0x80 != 0 { "yes" } else { "no" });
                }
            }
            2 | 128 => {}
            8 => {
                for at in (0..p.len.saturating_sub(3)).step_by(4) {
                    self.o.s("\n\t\t");
                    self.bgp_family(p, at, p.u8(at + 2)?)?;
                    say!(self, ", Count: {}", p.u8(at + 3)?);
                }
            }
            65 => {
                self.o.s("\n\t\t 4 Byte AS ");
                self.system(p.u32(0)?);
            }
            69 => {
                if p.len == 0 || p.len % 4 != 0 {
                    self.o.s(" (bogus)");
                    return Ok(true);
                }
                for at in (0..p.len).step_by(4) {
                    self.o.s("\n\t\t");
                    self.bgp_family(p, at, p.u8(at + 2)?)?;
                    self.o.s(", Send/Receive: ");
                    match p.u8(at + 3)? {
                        1 => self.o.s("Receive"),
                        2 => self.o.s("Send"),
                        3 => self.o.s("Both"),
                        other => say!(self, "Bogus (0x{other:02x})"),
                    }
                }
            }
            _ => {
                if kind != 71 {
                    say!(self, "\n\t\tno decoder for Capability {kind}");
                }
                if self.opt.verbose < 2 && kind != 71 {
                    self.dump_under("\n\t\t", p, p.len);
                }
            }
        }
        if self.opt.verbose > 1 && p.len > 0 {
            self.dump_under("\n\t\t", p, p.len);
        }
        Ok(true)
    }

    fn bgp_notification(&mut self, p: Part<'_>) -> Done {
        if p.len < 21 {
            return Ok(());
        }
        let (kind, reason) = (p.u8(19)?, p.u8(20)?);
        self.o.s(", ");
        let error = usize::from(kind)
            .checked_sub(1)
            .and_then(|n| ERRORS.get(n));
        self.o.s(error.map_or("Unknown Error", |e| e.0));
        say!(self, " ({kind})");
        let Some((_, reasons)) = error else {
            return Ok(());
        };
        if reasons.is_empty() {
            return Ok(());
        }
        self.o.s(match kind {
            5 | 7 => " subcode ",
            _ => ", subcode ",
        });
        self.named(reasons, reason, "Unknown");
        say!(self, " ({reason})");
        // RFC 4486: which routes were too many.
        if kind == 6 && reason == 1 && p.len >= 28 {
            self.o.s(", ");
            self.bgp_family(p, 21, p.u8(23)?)?;
            say!(self, ", Max Prefixes: {}", p.u32(24)?);
        }
        // RFC 9003: what the operator has to say.
        if kind == 6 && matches!(reason, 2 | 4) && p.len >= 22 {
            let size = usize::from(p.u8(21)?);
            if size == 0 {
                self.o.s(", no Shutdown Communication");
                return Ok(());
            }
            let mut end = 21;
            if 22 + size > p.len {
                self.o.s(", invalid Shutdown Communication length");
            } else {
                say!(self, ", Shutdown Communication (length: {size}): \"");
                self.o.text(p.get(22, size)?);
                self.o.c(b'"');
                end = 22 + size;
            }
            if end < p.len {
                say!(self, ", Data: (length: {})", p.len - end);
                self.dump_under("\n\t\t", p.within(end, p.len - end), p.len - end);
            }
        }
        Ok(())
    }

    fn bgp_update(&mut self, p: Part<'_>) -> Done {
        if p.len < 23 {
            return Err(Cut);
        }
        let gone = p.size(HEAD)?;
        let mut at = HEAD + 2;
        if gone > 0 {
            if at + gone + 2 > p.len {
                return Err(Cut);
            }
            self.o.s("\n\t  Withdrawn routes:");
            self.bgp_plain_routes("\n\t    ", p.within(at, gone))?;
            at += gone;
        }
        let size = p.size(at)?;
        at += 2;
        if size == 0 && at == p.len {
            // One that only takes routes back is none (RFC 4724 section 2).
            if gone == 0 {
                self.o.s("\n\t  End-of-Rib Marker (empty NLRI)");
            }
            return Ok(());
        }
        if size > 0 {
            if at + size > p.len {
                return Err(Cut);
            }
            self.bgp_attributes(p.within(at, size), "\n\t  ", 0)?;
            at += size;
        }
        if at < p.len {
            self.o.s("\n\t  Updated routes:");
            self.bgp_plain_routes("\n\t    ", p.within(at, p.len - at))?;
        }
        Ok(())
    }
    fn bgp_plain_routes(&mut self, indent: &str, p: Part<'_>) -> Done {
        let mut at = 0;
        let path = has_paths(p, 0, 32);
        while at < p.len {
            let start = self.o.0.len();
            self.o.s(indent);
            let skip = if path { 4 } else { 0 };
            match self.bgp_prefix(p.within(at + skip, p.len - at - skip), Address::Four) {
                Ok(Route::Good(size)) => {
                    if path {
                        say!(self, "   Path Id: {}", p.u32(at)?);
                    }
                    at += skip + size;
                }
                Ok(Route::Bad) => {
                    self.o.s("(illegal prefix length)");
                    break;
                }
                Err(Cut) => {
                    self.o.0.truncate(start);
                    return Err(Cut);
                }
            }
        }
        Ok(())
    }

    /// The attributes of routes, some of which hold others (RFC 6368).
    fn bgp_attributes(&mut self, p: Part<'_>, indent: &'static str, depth: u8) -> Done {
        let mut at = 0;
        while at < p.len {
            if at + 2 > p.len {
                return Err(Cut);
            }
            let (flags, kind) = (p.u8(at)?, p.u8(at + 1)?);
            let long = flags & 0x10 != 0;
            let head = if long { 4 } else { 3 };
            if at + head > p.len {
                return Err(Cut);
            }
            let size = if long {
                p.size(at + 2)?
            } else {
                usize::from(p.u8(at + 2)?)
            };
            self.o.s(indent);
            self.named(ATTRIBUTES, kind, "Unknown Attribute");
            say!(self, " ({kind}), length: {size}");
            if flags != 0 {
                self.o.s(", Flags [");
                for (bit, letter) in [(0x80, b'O'), (0x40, b'T'), (0x20, b'P'), (0x10, b'E')] {
                    if flags & bit != 0 {
                        self.o.c(letter);
                    }
                }
                if flags & 15 != 0 {
                    say!(self, "+{:x}", flags & 15);
                }
                self.o.s("]: ");
            }
            at += head;
            if at + size > p.len {
                self.o.s(" [path attrs too short]");
                break;
            }
            self.bgp_attribute(kind, p.within(at, size), depth)?;
            at += size;
        }
        Ok(())
    }

    fn bgp_attribute(&mut self, kind: u8, p: Part<'_>, depth: u8) -> Done {
        let whole = |n: usize| p.len % n == 0;
        let good = match kind {
            1 => p.len == 1,
            2 | 17 => p.len % 2 == 0,
            3 | 4 | 5 | 9 => p.len == 4,
            6 => p.len == 0,
            7 => p.len == 6 || p.len == 8,
            18 => p.len == 8,
            8 | 10 => whole(4),
            16 => whole(8),
            32 => p.len > 0 && whole(12),
            _ => true,
        };
        if !good {
            self.o.s("invalid len");
        }
        let mut unknown = false;
        match kind {
            _ if !good => {}
            1 => {
                let origin = p.u8(0)?;
                self.o.s(match origin {
                    0 => "IGP",
                    1 => "EGP",
                    2 => "Incomplete",
                    _ => "Unknown Origin Typecode",
                });
            }
            2 | 17 => self.bgp_path(kind == 17, p)?,
            3 | 9 => self.o.ip4(p.array(0)?),
            4 | 5 => self.o.dec(p.u32(0)?),
            6 => {}
            7 | 18 => {
                self.o.s(" AS #");
                let at = p.len - 4;
                let system = if at == 2 {
                    u32::from(p.u16(0)?)
                } else {
                    p.u32(0)?
                };
                self.system(system);
                self.o.s(", origin ");
                self.o.ip4(p.array(at)?);
            }
            8 => {
                let mut named = false;
                for at in (0..p.len).step_by(4) {
                    let value = p.u32(at)?;
                    let name = name_of(COMMUNITIES, value);
                    let after_name = std::mem::replace(&mut named, name.is_some());
                    match name {
                        Some(name) => self.o.s(name),
                        None => {
                            if after_name {
                                self.o.s(", ");
                            }
                            say!(self, "{}:{}", value >> 16, value & 0xffff);
                            if at + 4 < p.len {
                                self.o.s(", ");
                            }
                        }
                    }
                }
            }
            10 => {
                for at in (0..p.len).step_by(4) {
                    if at > 0 {
                        self.o.s(", ");
                    }
                    self.o.ip4(p.array(at)?);
                }
            }
            14 => self.bgp_reach(p)?,
            15 => self.bgp_unreach(p)?,
            16 => {
                for at in (0..p.len).step_by(8) {
                    self.bgp_extended(p.within(at, 8))?;
                }
            }
            22 => self.bgp_tunnel(p)?,
            26 => self.bgp_metric(p)?,
            32 => {
                self.o.s("\n\t    ");
                for at in (0..p.len).step_by(12) {
                    if at > 0 {
                        self.o.s(", ");
                    }
                    say!(
                        self,
                        "{}:{}:{}",
                        p.u32(at)?,
                        p.u32(at + 4)?,
                        p.u32(at + 8)?
                    );
                }
            }
            128 => {
                if p.len < 4 {
                    return Err(Cut);
                }
                self.o.s("\n\t    Origin AS: ");
                self.system(p.u32(0)?);
                if depth < 10 {
                    self.bgp_attributes(p.within(4, p.len - 4), "\n\t      ", depth + 1)?;
                } else {
                    self.o.s("\n\t      [too many sets in each other]");
                }
            }
            _ => unknown = true,
        }
        if unknown {
            say!(self, "\n\t    no Attribute {kind} decoder");
        }
        if unknown || self.opt.verbose > 1 && !(good && matches!(kind, 32 | 128)) {
            self.dump_under("\n\t    ", p, p.len);
        }
        Ok(())
    }

    /// The networks that a route came through. The two ends have agreed on numbers of two bytes
    /// or of four, which the message does not say: it is two if the path then makes sense.
    fn bgp_path(&mut self, four: bool, p: Part<'_>) -> Done {
        if p.len == 0 {
            self.o.s("empty");
            return Ok(());
        }
        let four = four || !fits_two(p);
        let width = if four { 4 } else { 2 };
        let mut at = 0;
        while at < p.len {
            let kind = p.u8(at)?;
            self.o.s(match kind {
                1 => "{ ",
                2 => "",
                3 => "( ",
                4 => "({ ",
                _ => "?",
            });
            let count = usize::from(p.u8(at + 1)?);
            at += 2;
            for _ in 0..count {
                let system = if four {
                    p.u32(at)?
                } else {
                    u32::from(p.u16(at)?)
                };
                self.system(system);
                self.o.c(b' ');
                at += width;
            }
            self.o.s(match kind {
                1 => "}",
                2 => "",
                3 => ")",
                4 => "})",
                _ => "?",
            });
        }
        Ok(())
    }

    fn bgp_extended(&mut self, p: Part<'_>) -> Done {
        let kind = p.u16(0)?;
        self.o.s("\n\t    ");
        self.named(EXTENDED, kind, "unknown extd community typecode");
        say!(self, " (0x{kind:04x}), Flags [");
        self.bits(
            u32::from(kind),
            &[(0x8000, "vendor-specific"), (0x4000, "non-transitive")],
        );
        self.o.s("]: ");
        match kind {
            0x0002 | 0x0003 | 0x000a => {
                say!(self, "{}:{} (= ", p.u16(2)?, p.u32(4)?);
                self.o.ip4(p.array(4)?);
                self.o.c(b')');
            }
            0x0102 | 0x0103 | 0x010b | 0xf10a => {
                self.o.ip4(p.array(2)?);
                say!(self, ":{}", p.u16(6)?);
            }
            0x0202 | 0x0203 => {
                self.system(p.u32(2)?);
                say!(self, ":{}", p.u16(6)?);
            }
            0x0005 | 0x0105 | 0x0205 | 0x8005 | 0x0107 | 0x8001 => self.o.ip4(p.array(2)?),
            0x0306 | 0x8000 => {
                self.o.s("area:");
                self.o.ip4(p.array(2)?);
                self.o.s(", router-type:");
                self.named(AREAS, p.u8(6)?, "unknown (");
                if name_of(AREAS, u32::from(p.u8(6)?)).is_none() {
                    say!(self, "0x{:02x})", p.u8(6)?);
                }
                self.o.s(", metric-type:");
                let external = matches!(p.u8(6)?, 5 | 7);
                let second = p.u8(7)? & 1 != 0;
                if second {
                    self.o.s("E2");
                }
                if external {
                    self.o.s("E1");
                }
            }
            0x030c => {
                self.o.s("Tunnel type: ");
                self.named(TUNNELS, p.u16(6)?, "unknown encaps");
            }
            0x4004 => {
                let rate = f32::from_be_bytes(p.array(4)?);
                say!(
                    self,
                    "bandwidth: {:.3} Mbps",
                    f64::from(rate) * 8.0 / 1_000_000.0
                );
            }
            0x800a => {
                self.named(LAYER_2, p.u8(2)?, "unknown encaps");
                say!(
                    self,
                    " Control Flags [0x{:02x}]:MTU {}",
                    p.u8(3)?,
                    p.u16(4)?
                );
            }
            0x0009 => {
                self.o.s("AS ");
                self.system(u32::from(p.u16(2)?));
            }
            _ => self.o.hexes(p.get(2, 6)?),
        }
        Ok(())
    }

    /// Over which tunnel the multicast of a private network goes.
    fn bgp_tunnel(&mut self, p: Part<'_>) -> Done {
        if p.len < 5 {
            return Err(Cut);
        }
        let (flags, kind) = (p.u8(0)?, p.u8(1)?);
        self.o.s("\n\t    Tunnel-type ");
        self.named(PMSI, kind, "Unknown");
        say!(self, " ({kind}), Flags [");
        self.bits(u32::from(flags), &[(1, "Leaf Information required")]);
        say!(self, "], MPLS Label {}", p.u24(2)? >> 4);
        let (first, second) = match kind {
            1 => ("Extended-Tunnel-ID ", ", P2MP-ID 0x"),
            2 | 7 => ("Root-Node ", ", LSP-ID 0x"),
            3 => ("Root-Node ", ", P-Group "),
            4 | 5 => ("Sender ", ", P-Group "),
            6 => ("Tunnel-Endpoint ", ""),
            _ => {
                if self.opt.verbose < 2 {
                    self.dump_under("\n\t      ", p.within(5, p.len - 5), p.len - 5);
                }
                return Ok(());
            }
        };
        if p.len < if second.is_empty() { 9 } else { 13 } {
            return Err(Cut);
        }
        self.o.s("\n\t      ");
        self.o.s(first);
        self.o.ip4(p.array(5)?);
        self.o.s(second);
        match kind {
            1 | 2 | 7 => say!(self, "{:08x}", p.u32(9)?),
            3..=5 => self.o.ip4(p.array(9)?),
            _ => {}
        }
        Ok(())
    }

    fn bgp_metric(&mut self, p: Part<'_>) -> Done {
        let mut at = 0;
        while at < p.len {
            if at + 3 > p.len {
                return Err(Cut);
            }
            let (kind, size) = (p.u8(at)?, p.size(at + 1)?);
            self.o.s("\n\t    ");
            self.o.s(if kind == 1 { "AIGP" } else { "Unknown" });
            say!(self, " TLV ({kind}), length {size}");
            if size < 3 || at + size > p.len {
                return Err(Cut);
            }
            if kind == 1 && size == 11 {
                say!(self, ", metric {}", p.u64(at + 3)?);
            } else if self.opt.verbose < 2 {
                self.dump_under("\n\t      ", p.within(at + 3, size - 3), size - 3);
            }
            at += size;
        }
        Ok(())
    }

    /// `AFI: IPv4 (1), SAFI: Unicast (1)`, and how its routes are written.
    fn bgp_kind(&mut self, p: Part<'_>) -> Done<Option<Routes>> {
        let (family, next) = (p.u16(0)?, p.u8(2)?);
        self.o.s("\n\t    AFI: ");
        self.named(FAMILIES, family, "Unknown AFI");
        say!(self, " ({family}), ");
        if next > 128 {
            self.o.s("vendor specific ");
        }
        self.o.s("SAFI: ");
        self.named(SUBSEQUENT, next, "Unknown SAFI");
        say!(self, " ({next})");
        let known = routes(family, next);
        if known.is_none() {
            say!(self, "\n\t    no AFI {family} / SAFI {next} decoder");
            if self.opt.verbose < 2 {
                self.dump_under("\n\t    ", p, p.len);
            }
        }
        Ok(known)
    }

    fn bgp_reach(&mut self, p: Part<'_>) -> Done {
        if p.len < 3 {
            return Err(Cut);
        }
        let Some(kind) = self.bgp_kind(p)? else {
            return Ok(());
        };
        if p.len < 4 {
            return Err(Cut);
        }
        let size = usize::from(p.u8(3)?);
        if 4 + size > p.len {
            return Err(Cut);
        }
        p.need(4 + size)?;
        if size > 0 {
            self.o.s("\n\t    nexthop: ");
            self.bgp_next_hops(kind, p.within(4, size))?;
        }
        say!(self, ", nh-length: {size}");
        let mut at = 4 + size;
        if at >= p.len {
            return Err(Cut);
        }
        // Points where the network is attached, of which RFC 4760 has only the place left.
        let points = p.u8(at)?;
        at += 1;
        if points > 0 {
            say!(self, "\n\t    {points} SNPA");
            for _ in 0..points {
                if at >= p.len {
                    return Err(Cut);
                }
                let half = usize::from(p.u8(at)?);
                say!(self, "\n\t      {half} bytes");
                at += 1 + half;
            }
        } else {
            self.o.s(", no SNPA");
        }
        if at < p.len {
            self.bgp_routes(kind, p.within(at, p.len - at))?;
        }
        Ok(())
    }

    /// Where the routes lead. The length says which address it is, as routes of IPv4 can lead over
    /// IPv6 (RFC 8950 section 3), and the other way around (RFC 4798). Behind an address of IPv6
    /// can be the one of its link.
    fn bgp_next_hops(&mut self, kind: Routes, p: Part<'_>) -> Done {
        let (address, private) = match kind {
            Routes::Plain(a) | Routes::Labeled(a) => (a, false),
            Routes::Private(a) => (a, true),
            _ => (Address::Four, false),
        };
        let (address, private) = match (address, p.len) {
            (Address::Osi, _) => (address, private),
            (_, 4) if !private => (Address::Four, false),
            (_, 16 | 32) => (Address::Six, false),
            (_, 12) if private => (Address::Four, true),
            (_, 24 | 48) if private => (Address::Six, true),
            _ => (address, private),
        };
        let mark = if private { 8 } else { 0 };
        let mut at = 0;
        while at < p.len {
            if at > 0 {
                self.o.s(", ");
            }
            let left = p.len - at;
            let size = match address {
                Address::Osi => left,
                a => mark + a.bits() / 8,
            };
            if left < size || address == Address::Osi && left < if private { 9 } else { 1 } {
                self.o.s("invalid len");
                break;
            }
            if private {
                self.o.s("RD: ");
                self.distinguisher(p.array(at)?);
                self.o.s(", ");
            }
            at += mark;
            match address {
                Address::Four => self.o.ip4(p.array(at)?),
                Address::Six => self.o.ip6(&p.array(at)?),
                Address::Osi => self.osi(p.get(at, size - mark)?),
            }
            at += size - mark;
        }
        Ok(())
    }

    fn bgp_unreach(&mut self, p: Part<'_>) -> Done {
        if p.len < 3 {
            return Err(Cut);
        }
        let Some(kind) = self.bgp_kind(p)? else {
            return Ok(());
        };
        if p.len == 3 {
            self.o.s("\n\t      End-of-Rib Marker (empty NLRI)");
            return Ok(());
        }
        self.bgp_routes(kind, p.within(3, p.len - 3))
    }

    fn bgp_routes(&mut self, kind: Routes, p: Part<'_>) -> Done {
        let mut at = 0;
        let path = match kind {
            Routes::Plain(a) => has_paths(p, 0, a.bits()),
            Routes::Labeled(a) => has_paths(p, 24, a.bits()),
            Routes::Private(a) => has_paths(p, 88, a.bits()),
            _ => false,
        };
        let skip = if path { 4 } else { 0 };
        while at < p.len {
            let rest = p.within(at + skip, p.len - at - skip);
            let start = self.o.0.len();
            self.o.s("\n\t      ");
            let done = match kind {
                Routes::Plain(a) => self.bgp_prefix(rest, a),
                Routes::Labeled(a) => self.bgp_labeled(rest, a, false),
                Routes::Private(a) => self.bgp_labeled(rest, a, true),
                Routes::Multicast => self.bgp_multicast(rest),
                Routes::Trees => self.bgp_tree(rest),
                Routes::Targets => self.bgp_target(rest),
                Routes::Layer2 => self.bgp_layer_2(rest),
            };
            match done {
                Ok(Route::Good(size)) => {
                    if path {
                        say!(self, "   Path Id: {}", p.u32(at)?);
                    }
                    at += skip + size;
                }
                Ok(Route::Bad) => {
                    self.o.0.truncate(start);
                    self.o.s(match kind {
                        Routes::Targets => "\n\t      (illegal prefix length)",
                        _ => "\n\t    (illegal prefix length)",
                    });
                    break;
                }
                Err(Cut) => {
                    if self.o.0.len() == start + 8 {
                        self.o.0.truncate(start);
                    }
                    return Err(Cut);
                }
            }
        }
        Ok(())
    }

    /// The first `bits` of an address, with zeros behind them.
    fn prefix(&mut self, p: Part<'_>, at: usize, bits: usize, address: Address) -> Done {
        let size = bits.div_ceil(8);
        if at + size > p.len {
            return Err(Cut);
        }
        let mut bytes = [0; 20];
        bytes[..size].copy_from_slice(p.get(at, size)?);
        if bits % 8 != 0 {
            bytes[size - 1] &= 0xff << (8 - bits % 8);
        }
        match address {
            Address::Four => self.o.ip4([bytes[0], bytes[1], bytes[2], bytes[3]]),
            Address::Six => {
                let mut six = [0; 16];
                six.copy_from_slice(&bytes[..16]);
                self.o.ip6(&six);
            }
            Address::Osi => self.osi(&bytes[..size]),
        }
        say!(self, "/{bits}");
        Ok(())
    }
    fn bgp_prefix(&mut self, p: Part<'_>, address: Address) -> Done<Route> {
        let bits = usize::from(p.u8(0)?);
        if bits > address.bits() {
            return Ok(Route::Bad);
        }
        self.prefix(p, 1, bits, address)?;
        Ok(Route::Good(1 + bits.div_ceil(8)))
    }
    /// A route with an MPLS label, and the mark that tells private networks apart.
    fn bgp_labeled(&mut self, p: Part<'_>, address: Address, private: bool) -> Done<Route> {
        let bits = usize::from(p.u8(0)?);
        let front = if private { 11 } else { 3 };
        let Some(inner) = bits
            .checked_sub(8 * front)
            .filter(|b| *b <= address.bits())
        else {
            return Ok(Route::Bad);
        };
        if 1 + bits.div_ceil(8) > p.len {
            return Err(Cut);
        }
        p.need(1 + bits.div_ceil(8))?;
        if private {
            self.o.s("RD: ");
            self.distinguisher(p.array(4)?);
            self.o.s(", ");
        }
        self.prefix(p, 1 + front, inner, address)?;
        let label = p.u24(1)?;
        say!(self, ", label:{} ", label >> 4);
        self.o.s(if label & 1 != 0 {
            "(bottom)"
        } else {
            "(BOGUS: Bottom of Stack NOT set!)"
        });
        Ok(Route::Good(1 + bits.div_ceil(8)))
    }

    /// A tree over which multicast goes (RFC 6037).
    fn bgp_tree(&mut self, p: Part<'_>) -> Done<Route> {
        if p.u8(0)? != 128 {
            return Ok(Route::Bad);
        }
        if p.len < 17 {
            return Err(Cut);
        }
        p.need(17)?;
        self.o.s("RD: ");
        self.distinguisher(p.array(1)?);
        self.o.s(", VPN IP Address: ");
        self.o.ip4(p.array(9)?);
        self.o.s(", MC Group Address: ");
        self.o.ip4(p.array(13)?);
        Ok(Route::Good(17))
    }

    /// Which routes a network wants to hear of (RFC 4684).
    fn bgp_target(&mut self, p: Part<'_>) -> Done<Route> {
        let bits = usize::from(p.u8(0)?);
        if bits == 0 {
            self.o.s("default route target");
            return Ok(Route::Good(1));
        }
        if !(32..=96).contains(&bits) {
            return Ok(Route::Bad);
        }
        let size = 1 + bits.div_ceil(8);
        if size > p.len {
            return Err(Cut);
        }
        p.need(size)?;
        self.o.s("origin AS: ");
        self.system(p.u32(1)?);
        self.o.s(", route-target: ");
        let bits = bits - 32;
        let there = p.get(5, size - 5)?;
        let mut target = [0; 8];
        target[..there.len()].copy_from_slice(there);
        if bits % 8 != 0 {
            target[there.len() - 1] &= 0xff << (8 - bits % 8);
        }
        let part = Part { d: &target, len: 8 };
        match bits {
            0 => {
                self.o.s("0:0/0");
                return Ok(Route::Good(size));
            }
            1..=15 => {
                say!(self, "partial-type: (");
                self.o.hexes(&target[..there.len()]);
                say!(self, "/{bits})");
                return Ok(Route::Good(size));
            }
            _ => {}
        }
        match part.u16(0)? {
            2 => {
                self.system(u32::from(part.u16(2)?));
                say!(self, ":{}", part.u32(4)?);
            }
            0x0102 => {
                self.o.ip4(part.array(2)?);
                say!(self, ":{}", part.u16(6)?);
            }
            0x0202 => {
                self.system(part.u32(2)?);
                say!(self, ":{}", part.u16(6)?);
            }
            _ => self.o.s("unknown RT type"),
        }
        say!(self, "/{bits} (");
        for (i, pair) in target[..there.len()].chunks(2).enumerate() {
            if i > 0 {
                self.o.c(b' ');
            }
            self.o.hexes(pair);
        }
        self.o.c(b')');
        Ok(Route::Good(size))
    }

    /// A site of a network that is bridged (RFC 4761), and which of its circuits are up
    /// (RFC 6624).
    fn bgp_layer_2(&mut self, p: Part<'_>) -> Done<Route> {
        if p.len < 2 {
            return Err(Cut);
        }
        let size = p.size(0)?;
        if size < 17 || size + 2 > p.len {
            return Err(Cut);
        }
        p.need(19)?;
        self.o.s("RD: ");
        self.distinguisher(p.array(2)?);
        say!(
            self,
            ", CE-ID: {}, Label-Block Offset: {}, Size: {}, Label Base {}",
            p.u16(10)?,
            p.u16(12)?,
            p.u16(14)?,
            p.u24(16)? >> 4
        );
        let mut at = 19;
        while at < size + 2 {
            if at + 3 > size + 2 {
                return Err(Cut);
            }
            // The length counts bits.
            let (kind, bits) = (p.u8(at)?, p.size(at + 1)?);
            self.o.s("\n\t\t");
            self.o.s(if kind == 1 {
                "circuit status vector"
            } else {
                "unknown TLV"
            });
            say!(self, " ({kind}) length: {bits}: 0x");
            let there = bits.div_ceil(8);
            let left = size + 2 - at - 3;
            self.o.hexes(p.get(at + 3, there.min(left))?);
            if there > left {
                self.o.s(" (ran past the end)");
                return Err(Cut);
            }
            at += 3 + there;
        }
        Ok(Route::Good(size + 2))
    }

    /// The routes of multicast in private networks (RFC 6514).
    fn bgp_multicast(&mut self, p: Part<'_>) -> Done<Route> {
        if p.len < 2 {
            return Err(Cut);
        }
        let (kind, size) = (p.u8(0)?, usize::from(p.u8(1)?));
        self.o.s("Route-Type: ");
        self.named(MULTICAST, kind, "Unknown");
        say!(self, " ({kind}), length: {size}");
        if 2 + size > p.len {
            return Err(Cut);
        }
        let v = p.within(2, size);
        let mark = |show: &mut Self| -> Done {
            if v.len < 8 {
                return Err(Cut);
            }
            show.o.s(", RD: ");
            show.distinguisher(v.array(0)?);
            Ok(())
        };
        match kind {
            1 => {
                mark(self)?;
                self.o.s(", Originator ");
                self.originator(v.within(8, v.len - 8))?;
            }
            2 => {
                mark(self)?;
                if v.len < 12 {
                    return Err(Cut);
                }
                self.o.s(", Source-AS ");
                self.system(v.u32(8)?);
            }
            3 => {
                mark(self)?;
                let used = self.source_and_group(v.within(8, v.len - 8))?;
                self.o.s(", Originator ");
                self.originator(v.within(8 + used, v.len - 8 - used))?;
            }
            5 => {
                mark(self)?;
                self.source_and_group(v.within(8, v.len - 8))?;
            }
            6 | 7 => {
                mark(self)?;
                if v.len < 12 {
                    return Err(Cut);
                }
                self.o.s(", Source-AS ");
                self.system(v.u32(8)?);
                self.source_and_group(v.within(12, v.len - 12))?;
            }
            _ => {}
        }
        Ok(Route::Good(2 + size))
    }
    fn originator(&mut self, p: Part<'_>) -> Done {
        match p.len {
            4 => self.o.ip4(p.array(0)?),
            16 => self.o.ip6(&p.array(0)?),
            n => say!(self, "bogus address length {}", n * 8),
        }
        Ok(())
    }
    /// Two addresses, each behind the number of its bits. Gives how many bytes they have.
    fn source_and_group(&mut self, p: Part<'_>) -> Done<usize> {
        let mut at = 0;
        for name in [", Source ", ", Group "] {
            if at >= p.len {
                return Err(Cut);
            }
            let bits = usize::from(p.u8(at)?);
            at += 1;
            if at + bits / 8 > p.len {
                return Err(Cut);
            }
            if bits > 0 {
                self.o.s(name);
                self.originator(p.within(at, bits / 8))?;
            }
            at += bits / 8;
        }
        Ok(at)
    }

    /// The number of a network, with `-b` as RFC 5396 writes one of more than 16 bits.
    pub(super) fn system(&mut self, number: u32) {
        if self.opt.as_dots && number > 0xffff {
            say!(self, "{}.{}", number >> 16, number & 0xffff);
        } else {
            self.o.dec(number);
        }
    }
    /// What tells the same address in two private networks apart (RFC 4364).
    fn distinguisher(&mut self, d: [u8; 8]) {
        let p = Part { d: &d, len: 8 };
        let (Ok(kind), Ok(a), Ok(b), Ok(c)) = (p.u16(0), p.u16(2), p.u16(4), p.u16(6)) else {
            return;
        };
        let low = u32::from(b) << 16 | u32::from(c);
        let high = [d[2], d[3], d[4], d[5]];
        match kind {
            0 => {
                say!(self, "{a}:{low} (= ");
                self.o.ip4([d[4], d[5], d[6], d[7]]);
                self.o.c(b')');
            }
            1 => {
                self.o.ip4(high);
                say!(self, ":{c}");
            }
            2 => {
                self.system(u32::from(a) << 16 | u32::from(b));
                say!(self, ":{c} (");
                self.o.ip4(high);
                say!(self, ":{c})");
            }
            _ => self.o.s("unknown RD format"),
        }
    }
    /// An address of OSI: hex, with a dot after the first byte and after every second one.
    pub(super) fn osi(&mut self, bytes: &[u8]) {
        if bytes.is_empty() || bytes.len() > 20 {
            return self.o.s("isonsap_string: illegal length");
        }
        for (i, &byte) in bytes.iter().enumerate() {
            if i % 2 == 1 {
                self.o.c(b'.');
            }
            self.o.hex2(byte);
        }
    }
}

/// Whether each route has the number of its path in front (RFC 7911). The two ends have agreed
/// on that, and the message does not say so: it is what makes sense of the list.
fn has_paths(p: Part<'_>, front: usize, most: usize) -> bool {
    let whole = |skip: usize| {
        let mut at = 0;
        while at < p.len {
            let Ok(bits) = p.u8(at + skip).map(usize::from) else {
                // What was not captured says nothing against it.
                return at + skip >= p.d.len() && at + skip < p.len;
            };
            if bits < front || bits > front + most {
                return false;
            }
            at += skip + 1 + bits.div_ceil(8);
        }
        at == p.len
    };
    !whole(0) && whole(4)
}

/// Whether a path is made of whole segments if its numbers have two bytes.
fn fits_two(p: Part<'_>) -> bool {
    let mut at = 0;
    while at < p.len {
        let (Ok(kind), Ok(count)) = (p.u8(at), p.u8(at + 1)) else {
            // What was not captured says nothing against it.
            return true;
        };
        if !(1..=4).contains(&kind) || count == 0 {
            return false;
        }
        at += 2 + 2 * usize::from(count);
    }
    at == p.len
}
