//! OSPF, by which the routers of a network tell each other of their links: version 2
//! (RFC 2328) and version 3 for IPv6 (RFC 5340). What the opaque advertisements hold is of
//! RFC 3630 and 4203 (traffic engineering), RFC 3623 (graceful restart), and RFC 4970 (what a
//! router can do), and the block behind a packet of RFC 5613.
use super::*;

const PACKETS: &[(u32, &str)] = &[
    (1, "Hello"),
    (2, "Database Description"),
    (3, "LS-Request"),
    (4, "LS-Update"),
    (5, "LS-Ack"),
];
const OPTIONS: &[(u32, &str)] = &[
    (0x01, "MultiTopology"),
    (0x02, "External"),
    (0x04, "Multicast"),
    (0x08, "NSSA"),
    (0x10, "LLS"),
    (0x20, "Demand Circuit"),
    (0x40, "Opaque"),
    (0x80, "Up/Down"),
];
const AUTHENTICATION: &[(u32, &str)] = &[(0, "none"), (1, "simple"), (2, "MD5")];
const DESCRIPTION: &[(u32, &str)] = &[
    (4, "Init"),
    (2, "More"),
    (1, "Master"),
    (8, "OOBResync"),
];
const STATES: &[(u32, &str)] = &[
    (1, "Router"),
    (2, "Network"),
    (3, "Summary"),
    (4, "ASBR Summary"),
    (5, "External"),
    (6, "Multicast Group"),
    (7, "NSSA"),
    (9, "Link Local Opaque"),
    (10, "Area Local Opaque"),
    (11, "Domain Wide Opaque"),
];
const OPAQUE: &[(u32, &str)] = &[
    (1, "Traffic Engineering"),
    (3, "Graceful restart"),
    (4, "Router Information"),
];
const ROUTER: &[(u32, &str)] = &[
    (1, "ABR"),
    (2, "ASBR"),
    (4, "Virtual"),
    (8, "Wildcard"),
    (16, "Nt"),
];
const TOPOLOGIES: &[(u32, &str)] = &[
    (0, "default"),
    (1, "multicast"),
    (2, "management"),
];
const REASONS: &[(u32, &str)] = &[
    (0, "Unknown"),
    (1, "Software Restart"),
    (2, "Software Reload/Upgrade"),
    (3, "Control Processor Switch"),
];
/// The first bit is the leftmost one.
const ABLE: &[(u32, &str)] = &[
    (1 << 31, "graceful restart capable"),
    (1 << 30, "graceful restart helper"),
    (1 << 29, "Stub router support"),
    (1 << 28, "Traffic engineering"),
    (1 << 27, "p2p over LAN"),
    (1 << 26, "experimental traffic engineering"),
];
const LINKS: &[(u32, &str)] = &[
    (1, "Link Type"),
    (2, "Link ID"),
    (3, "Local Interface IP address"),
    (4, "Remote Interface IP address"),
    (5, "Traffic Engineering Metric"),
    (6, "Maximum Bandwidth"),
    (7, "Maximum Reservable Bandwidth"),
    (8, "Unreserved Bandwidth"),
    (9, "Administrative Group"),
    (11, "Link Local/Remote Identifier"),
    (14, "Link Protection Type"),
    (15, "Interface Switching Capability"),
    (16, "Shared Risk Link Group"),
    (17, "Bandwidth Constraints"),
];
pub(super) const PROTECTION: &[(u32, &str)] = &[
    (0x01, "Extra Traffic"),
    (0x02, "Unprotected"),
    (0x04, "Shared"),
    (0x08, "Dedicated 1:1"),
    (0x10, "Dedicated 1+1"),
    (0x20, "Enhanced"),
];
pub(super) const SWITCHING: &[(u32, &str)] = &[
    (1, "Packet-Switch Capable-1"),
    (2, "Packet-Switch Capable-2"),
    (3, "Packet-Switch Capable-3"),
    (4, "Packet-Switch Capable-4"),
    (51, "Layer-2 Switch Capable"),
    (100, "Time-Division-Multiplex"),
    (150, "Lambda-Switch Capable"),
    (200, "Fiber-Switch Capable"),
];
pub(super) const ENCODINGS: &[(u32, &str)] = &[
    (1, "Packet"),
    (2, "Ethernet V2/DIX"),
    (3, "ANSI/ETSI PDH"),
    (4, "Reserved"),
    (5, "SDH ITU-T G.707/SONET ANSI T1.105"),
    (6, "Reserved"),
    (7, "Digital Wrapper"),
    (8, "Lambda (photonic)"),
    (9, "Fiber"),
    (10, "Reserved"),
    (11, "FiberChannel"),
];
pub(super) const CONSTRAINTS: &[(u32, &str)] =
    &[(0, "Russian dolls"), (1, "maximum allocation")];

const OPTIONS6: &[(u32, &str)] = &[
    (0x0001, "V6"),
    (0x0002, "External"),
    (0x0004, "Deprecated"),
    (0x0008, "NSSA"),
    (0x0010, "Router"),
    (0x0020, "Demand Circuit"),
    (0x0100, "AFs Support"),
    (0x0200, "LLS"),
    (0x0400, "Authentication Trailer"),
];
const DESCRIPTION6: &[(u32, &str)] = &[
    (4, "Init"),
    (2, "More"),
    (1, "Master"),
    (8, "IPv6 MTU"),
];
const STATES6: &[(u32, &str)] = &[
    (1, "Router"),
    (2, "Network"),
    (3, "Inter-Area Prefix"),
    (4, "Inter-Area Router"),
    (5, "External"),
    (6, "Deprecated"),
    (7, "NSSA"),
    (8, "Link"),
    (9, "Intra-Area Prefix"),
    (10, "Intra-Area TE"),
    (11, "Grace"),
    (12, "Router Information"),
];
const SCOPES: &[(u32, &str)] = &[
    (0, "Link Local"),
    (1, "Area Local"),
    (2, "Domain Wide"),
    (3, "Unknown"),
];
const ROUTER6: &[(u32, &str)] = &[
    (0x01, "ABR"),
    (0x02, "External"),
    (0x04, "Virtual-Link Endpoint"),
    (0x08, "Deprecated"),
    (0x10, "NSSA Translator"),
];
const PREFIX: &[(u32, &str)] = &[
    (0x01, "No Unicast"),
    (0x02, "Local address"),
    (0x04, "Deprecated"),
    (0x08, "Propagate"),
    (0x10, "Down"),
];

impl Show {
    pub(super) fn ospf(&mut self, p: Part<'_>, six: bool) -> Done {
        let (version, kind) = (p.u8(0), p.u8(1));
        self.proto = if six { "ospf3" } else { "ospf2" };
        let (version, kind) = (version?, kind?);

        say!(self, "OSPFv{version}, ");
        self.named(
            PACKETS,
            kind,
            if six {
                "unknown packet type (%)"
            } else {
                "unknown LS-type %"
            },
        );
        // A digest and the block for this link stand behind the length that the packet says.
        let stated = p.size(2)?;
        let digest = if version == 2 && matches!(p.u16(14), Ok(2)) {
            p.u8(19).map_or(0, usize::from)
        } else {
            0
        };
        let length = if digest > 0 && stated + digest == p.len {
            stated
        } else {
            p.len
        };
        say!(self, ", length {length}");
        if self.opt.verbose == 0 || name_of(PACKETS, u32::from(kind)).is_none() {
            return Ok(());
        }
        if stated != length {
            if !six || stated > p.len {
                say!(self, " [len {stated}]");
            }
            if six && stated > p.len {
                return Ok(());
            }
        }
        let area = p.array::<4>(8)?;
        self.o.s("\n\tRouter-ID ");
        self.ip4(p.array(4)?);
        if area == [0; 4] {
            self.o.s(", Backbone Area");
        } else {
            self.o.s(", Area ");
            self.ip4(area);
        }
        if six {
            return if version == 3 {
                self.ospf_six(kind, stated, p)
            } else {
                Ok(())
            };
        }
        let method = p.u16(14)?;
        self.o.s(", Authentication Type: ");
        self.named(AUTHENTICATION, method, "unknown");
        say!(self, " ({method})");
        let key = p.get(16, 8)?;
        match method {
            0 => {}
            1 => {
                self.o.s("\n\tSimple text password: ");
                let end = key.iter().position(|b| *b == 0).unwrap_or(8);
                self.o.text(&key[..end]);
            }
            2 => say!(
                self,
                "\n\tKey-ID: {}, Auth-Length: {}, Crypto Sequence Number: 0x{:08x}",
                key[2],
                key[3],
                p.u32(20)?
            ),
            _ => return Ok(()),
        }
        if version != 2 {
            say!(self, " ospf [version {version}]");
            return Ok(());
        }
        let body = p.within(24, stated.min(p.len).saturating_sub(24));
        let local = self.ospf_body(kind, body)?;
        let at = stated + digest;
        if local && at < p.len {
            self.local_block(p.within(at, p.len.saturating_sub(at)), "\n\t  LLS: checksum: ")?;
        }
        Ok(())
    }

    /// Gives whether a block for this link alone follows the packet.
    fn ospf_body(&mut self, kind: u8, p: Part<'_>) -> Done<bool> {
        let mut options = 0;
        match kind {
            1 => {
                options = p.u8(6)?;
                self.o.s("\n\tOptions ");
                self.flags(u32::from(options), OPTIONS);
                say!(
                    self,
                    "\n\t  Hello Timer {}s, Dead Timer {}s, Mask ",
                    p.u16(4)?,
                    p.u32(8)?
                );
                self.ip4(p.array(0)?);
                say!(self, ", Priority {}", p.u8(7)?);
                let first = p.array(12)?;
                self.o.s("\n\t  Designated Router ");
                self.ip4(first);
                let second = p.array::<4>(16)?;
                if second != [0; 4] {
                    self.o.s(", Backup Designated Router ");
                    self.ip4(second);
                }
                self.neighbors(p, 20)?;
            }
            2 => {
                options = p.u8(2)?;
                self.o.s("\n\tOptions ");
                self.flags(u32::from(options), OPTIONS);
                let flags = p.u8(3)?;
                self.o.s(", DD Flags ");
                self.flags(u32::from(flags), DESCRIPTION);
                let most = p.u16(0)?;
                if most != 0 {
                    say!(self, ", MTU: {most}");
                }
                say!(self, ", Sequence: 0x{:08x}", p.u32(4)?);
                self.states(p, 8)?;
            }
            3 => {
                for at in (0..p.len).step_by(12) {
                    let router = p.array(at + 8)?;
                    self.o.s("\n\t  Advertising Router: ");
                    self.ip4(router);
                    let kind = p.u32(at)?;
                    self.o.s(", ");
                    self.named(STATES, kind, "unknown");
                    say!(self, " LSA ({kind})");
                    if (9..=11).contains(&kind) {
                        let which = p.u8(at + 4)?;
                        self.o.s(", Opaque-Type: ");
                        self.named(OPAQUE, which, "unknown");
                        say!(self, " LSA ({which}), Opaque-ID: {}", p.u24(at + 5)?);
                    } else {
                        self.o.s(", LSA-ID: ");
                        self.ip4(p.array(at + 4)?);
                    }
                }
            }
            4 => {
                let count = p.u32(0)?;
                say!(self, ", {count} LSA");
                if count != 1 {
                    self.o.c(b's');
                }
                let mut at = 4;
                for number in 1..=count {
                    if at >= p.d.len() {
                        return Err(Cut);
                    }
                    say!(self, "\n\t  LSA #{number}");
                    at += self.state(p, at)?;
                }
            }
            5 => self.states(p, 0)?,
            _ => {}
        }
        Ok(options & 0x10 != 0)
    }

    fn neighbors(&mut self, p: Part<'_>, from: usize) -> Done {
        if from >= p.len {
            return Ok(());
        }
        self.o.s("\n\t  Neighbor List:");
        for at in (from..p.len).step_by(4) {
            let router = p.array(at)?;
            self.o.s("\n\t    ");
            self.ip4(router);
        }
        Ok(())
    }

    /// The heads of advertisements.
    fn states(&mut self, p: Part<'_>, from: usize) -> Done {
        let mut at = from;
        while at < p.len {
            self.state_head(p, at)?;
            at += 20;
        }
        Ok(())
    }
    /// Gives the type of the advertisement and how many bytes follow its head.
    fn state_head(&mut self, p: Part<'_>, at: usize) -> Done<(u8, usize)> {
        let (age, length) = (p.u16(at)?, p.size(at + 18)?);
        self.o.s("\n\t  Advertising Router ");
        self.ip4(p.array(at + 8)?);
        say!(
            self,
            ", seq 0x{:08x}, age {age}s, length {}",
            p.u32(at + 12)?,
            length.saturating_sub(20)
        );
        let (options, kind) = (p.u8(at + 2)?, p.u8(at + 3)?);
        self.o.s("\n\t    ");
        self.named(STATES, kind, "unknown");
        say!(self, " LSA ({kind}), ");
        if (9..=11).contains(&kind) {
            let which = p.u8(at + 4)?;
            self.o.s("Opaque-Type ");
            self.named(OPAQUE, which, "unknown");
            say!(self, " LSA ({which}), Opaque-ID {}", p.u24(at + 5)?);
        } else {
            self.o.s("LSA-ID: ");
            self.ip4(p.array(at + 4)?);
        }
        self.o.s("\n\t    Options: ");
        self.flags(u32::from(options), OPTIONS);
        if length < 20 {
            return Err(Cut);
        }
        Ok((kind, length - 20))
    }

    /// One advertisement. Gives its length.
    fn state(&mut self, whole: Part<'_>, start: usize) -> Done<usize> {
        let (kind, size) = self.state_head(whole, start)?;
        let p = whole.within(start + 20, size);
        let mut raw = false;
        match kind {
            1 => {
                let flags = p.u8(0)?;
                self.o.s("\n\t    Router LSA Options: ");
                self.flags(u32::from(flags), ROUTER);
                let mut at = 4;
                for _ in 0..p.u16(2)? {
                    p.need(at + 12)?;
                    let (id, data) = (p.array::<4>(at)?, p.array::<4>(at + 4)?);
                    let (kind, more) = (p.u8(at + 8)?, usize::from(p.u8(at + 9)?));
                    let (first, second) = match kind {
                        1 => ("Neighbor Router-ID: ", ", Interface Address: "),
                        2 => ("Neighbor Network-ID: ", ", Interface Address: "),
                        3 => ("Stub Network: ", ", Mask: "),
                        4 => (
                            "Virtual Link: Neighbor Router-ID: ",
                            ", Interface Address: ",
                        ),
                        _ => {
                            say!(self, "\n\t      Unknown Router Link Type ({kind})");
                            return Ok(size + 20);
                        }
                    };
                    self.o.s("\n\t      ");
                    self.o.s(first);
                    self.ip4(id);
                    self.o.s(second);
                    self.ip4(data);
                    for i in 0..=more {
                        let at = at + 8 + 4 * i;
                        self.o.s("\n\t\ttopology ");
                        let topology = if i == 0 { 0 } else { p.u8(at)? };
                        self.named(TOPOLOGIES, topology, "Unknown");
                        say!(self, " ({topology}), metric {}", p.u16(at + 2)?);
                    }
                    at += 12 + 4 * more;
                }
            }
            2 => {
                self.o.s("\n\t    Mask ");
                self.ip4(p.array(0)?);
                self.o.s("\n\t    Connected Routers:");
                for at in (4..size).step_by(4) {
                    let router = p.array(at)?;
                    self.o.s("\n\t      ");
                    self.ip4(router);
                }
                raw = true;
            }
            3 | 4 => {
                if kind == 3 {
                    self.o.s("\n\t    Mask ");
                    self.ip4(p.array(0)?);
                }
                for at in (4..size).step_by(4) {
                    let value = p.u32(at)?;
                    let topology = value >> 24 & 0x7f;
                    self.o.s("\n\t\ttopology ");
                    self.named(TOPOLOGIES, topology, "Unknown");
                    say!(self, " ({topology}) metric {}", value & 0xff_ffff);
                }
                raw = true;
            }
            5 | 7 => {
                self.o.s("\n\t    Mask ");
                self.ip4(p.array(0)?);
                for at in (4..size).step_by(12) {
                    let value = p.u32(at)?;
                    let topology = value >> 24 & 0x7f;
                    self.o.s("\n\t\ttopology ");
                    self.named(TOPOLOGIES, topology, "Unknown");
                    say!(
                        self,
                        " ({topology}), type {}, metric {}",
                        if value >> 31 != 0 { 2 } else { 1 },
                        value & 0xff_ffff
                    );
                    let forward = p.array::<4>(at + 4)?;
                    if forward != [0; 4] {
                        self.o.s(", forward ");
                        self.ip4(forward);
                    }
                    let tag = p.array::<4>(at + 8)?;
                    if tag != [0; 4] {
                        self.o.s(", tag ");
                        self.ip4(tag);
                    }
                }
                raw = true;
            }
            6 => {
                // RFC 1584: the routers and networks of the area that have members.
                for at in (0..size).step_by(8) {
                    let (kind, id) = (p.u32(at)?, p.array(at + 4)?);
                    match kind {
                        1 => self.o.s("\n\t    Router Router-ID "),
                        2 => self.o.s("\n\t    Network Designated Router "),
                        _ => {
                            say!(self, "\n\t    unknown VertexType ({kind})");
                            break;
                        }
                    }
                    self.ip4(id);
                }
                raw = true;
            }
            9..=11 => match whole.u8(start + 4)? {
                1 => self.engineering(p)?,
                3 => {
                    self.grace(p)?;
                    raw = true;
                }
                4 => {
                    self.abilities(p)?;
                    raw = true;
                }
                _ => {
                    if self.opt.verbose < 2 {
                        self.dump_under("\n\t    ", p, size);
                        p.need(size)?;
                    }
                    raw = true;
                }
            },
            _ => raw = true,
        }
        if raw && self.opt.verbose > 1 {
            self.dump_under("\n\t    ", p, size);
            p.need(size)?;
        }
        Ok(size + 20)
    }

    /// Values with a type and a length. `go` shows one, and gives `false` for one it does not
    /// know, which then shows as bytes.
    fn grace(&mut self, p: Part<'_>) -> Done {
        let mut at = 0;
        while at < p.len {
            let (kind, size) = (p.u16(at)?, p.size(at + 2)?);
            self.o.s("\n\t    ");
            self.named(
                &[
                    (1, "Grace Period"),
                    (2, "Graceful restart Reason"),
                    (3, "IPv4 interface address"),
                ],
                kind,
                "unknown",
            );
            say!(self, " TLV ({kind}), length {size}, value: ");
            if at + 4 + size > p.len {
                self.o.s("\n\t    Bogus length ");
                say!(self, "{size} > remaining LSA length {}", p.len.saturating_sub(at + 4));
                return Err(Cut);
            }
            let value = p.within(at + 4, size);
            value.need(size)?;
            match (kind, size) {
                (1, 4) => say!(self, "{}s", value.u32(0)?),
                (2, 1) => {
                    let reason = value.u8(0)?;
                    self.named(REASONS, reason, "Unknown");
                    say!(self, " ({reason})");
                }
                (3, 4) => self.ip4(value.array(0)?),
                (1..=3, _) => say!(
                    self,
                    "\n\t    Bogus length {size} != {}",
                    if kind == 2 { 1 } else { 4 }
                ),
                _ if self.opt.verbose < 2 => self.dump_under("\n\t      ", value, size),
                _ => {}
            }
            at += 4 + size.next_multiple_of(4);
        }
        Ok(())
    }
    fn abilities(&mut self, p: Part<'_>) -> Done {
        let mut at = 0;
        while at < p.len {
            let (kind, size) = (p.u16(at)?, p.size(at + 2)?);
            self.o.s("\n\t    ");
            self.named(&[(1, "Router Capabilities")], kind, "unknown");
            say!(self, " TLV ({kind}), length: {size}, value: ");
            if at + 4 + size > p.len {
                return Err(Cut);
            }
            let value = p.within(at + 4, size);
            value.need(size)?;
            if kind == 1 && size == 4 {
                self.o.s("Capabilities: ");
                let able = value.u32(0)?;
                if able >> 26 == 0 {
                    self.o.s("Unknown");
                } else {
                    self.bits(able, ABLE);
                }
            } else if kind != 1 && self.opt.verbose < 2 {
                self.dump_under("\n\t      ", value, size);
            }
            at += 4 + size.next_multiple_of(4);
        }
        Ok(())
    }

    fn engineering(&mut self, p: Part<'_>) -> Done {
        let mut at = 0;
        while at < p.len {
            let (kind, size) = (p.u16(at)?, p.size(at + 2)?);
            self.o.s("\n\t    ");
            self.named(&[(1, "Router Address"), (2, "Link")], kind, "unknown");
            say!(self, " TLV ({kind}), length: {size}");
            let left = p.len - at - 4.min(p.len - at);
            if size > left {
                self.o.s(" (invalid)");
                return Ok(());
            }
            let value = p.within(at + 4, size);
            match kind {
                1 => {
                    if size < 4 {
                        self.o.s(" (invalid)");
                        return Ok(());
                    }
                    self.o.s(", ");
                    self.ip4(value.array(0)?);
                }
                2 => {
                    let mut inner = 0;
                    while inner < size {
                        let (kind, length) = (value.u16(inner)?, value.size(inner + 2)?);
                        self.o.s("\n\t      ");
                        self.named(LINKS, kind, "unknown");
                        say!(self, " subTLV ({kind}), length: {length}");
                        if inner + 4 + length > size {
                            say!(
                                self,
                                "\n\t    Remaining TLV length {} < {}",
                                size - inner,
                                length + 4
                            );
                            return Ok(());
                        }
                        if !self.link_value(kind, value.within(inner + 4, length))? {
                            return Ok(());
                        }
                        inner += 4 + length.next_multiple_of(4);
                    }
                }
                _ => self.dump_under(
                    if self.opt.verbose < 2 {
                        "\n\t      "
                    } else {
                        "\n\t    "
                    },
                    if self.opt.verbose < 2 {
                        value
                    } else {
                        p.within(at, size + 4)
                    },
                    if self.opt.verbose < 2 { size } else { size + 4 },
                ),
            }
            at += 4 + size.next_multiple_of(4);
        }
        Ok(())
    }
    /// Something about a link. `false`: it has the wrong length, and nothing after it counts.
    fn link_value(&mut self, kind: u16, p: Part<'_>) -> Done<bool> {
        let size = p.len;
        let wrong = match kind {
            1 if size != 1 => Some("1"),
            2 | 11 if size != 4 && size != 8 => Some("4 && != 8"),
            3..=7 | 9 | 14 if size != 4 => Some("4"),
            8 if size != 32 => Some("32"),
            _ => None,
        };
        if let Some(wrong) = wrong {
            say!(self, " != {wrong} (invalid)");
            return Ok(false);
        }
        p.need(size)?;
        match kind {
            1 => {
                let which = p.u8(0)?;
                self.o.s(", ");
                self.named(&[(1, "Point-to-point"), (2, "Multi-Access")], which, "Unknown");
                say!(self, " ({which})");
            }
            2 | 11 => {
                for at in (0..size).step_by(4) {
                    self.o.s(", ");
                    self.ip4(p.array(at)?);
                    say!(self, " (0x{:08x})", p.u32(at)?);
                }
            }
            3 | 4 => {
                self.o.s(", ");
                self.ip4(p.array(0)?);
            }
            5 => say!(self, ", Metric {}", p.u32(0)?),
            6 | 7 => say!(self, ", {:.3} Mbps", self::rate(p, 0)?),
            8 => {
                for class in 0..8 {
                    say!(
                        self,
                        "\n\t\tTE-Class {class}: {:.3} Mbps",
                        self::rate(p, 4 * class)?
                    );
                }
            }
            9 => say!(self, ", 0x{:08x}", p.u32(0)?),
            14 => {
                self.o.s(", ");
                self.bits(u32::from(p.u8(0)?), PROTECTION);
            }
            15 => {
                if size < 36 {
                    self.o.s(" < 36 (invalid)");
                    return Ok(false);
                }
                self.o.s("\n\t\tInterface Switching Capability: ");
                self.named(SWITCHING, p.u8(0)?, "Unknown");
                self.o.s("\n\t\tLSP Encoding: ");
                self.named(ENCODINGS, p.u8(1)?, "Unknown");
                self.o.s("\n\t\tMax LSP Bandwidth:");
                for level in 0..8 {
                    say!(
                        self,
                        "\n\t\t  priority level {level}: {:.3} Mbps",
                        self::rate(p, 4 + 4 * level)?
                    );
                }
            }
            16 => {
                if size > 0 {
                    self.o.s("\n\t\t  Shared risk group");
                    for at in (0..size - size % 4).step_by(4) {
                        self.o.s(if at == 0 { ": " } else { ", " });
                        self.o.dec(p.u32(at)?);
                    }
                }
            }
            17 => {
                if size > 0 {
                    let model = p.u8(0)?;
                    self.o.s("\n\t\tBandwidth Constraints Model ID: ");
                    self.named(CONSTRAINTS, model, "unknown");
                    say!(self, " ({model})");
                    if size > 36 {
                        say!(self, "\n\t\tlength {size} > 36 (invalid)");
                        return Ok(false);
                    }
                    for (class, at) in (4..size.saturating_sub(3)).step_by(4).enumerate() {
                        say!(
                            self,
                            "\n\t\t  Bandwidth constraint CT{class}: {:.3} Mbps",
                            self::rate(p, at)?
                        );
                    }
                }
            }
            _ => self.dump_under("\n\t\t", p, size),
        }
        Ok(true)
    }

    /// The block for this link (RFC 5613).
    fn local_block(&mut self, p: Part<'_>, title: &str) -> Done {
        let sum = p.u16(0)?;
        self.o.s(title);
        say!(self, "0x{sum:04x}");
        let words = p.size(2)?;
        say!(self, ", length: {words}");
        let mut at = 4;
        while at < 4 * words {
            let (kind, size) = (p.u16(at)?, p.size(at + 2)?);
            self.o.s("\n\t    ");
            self.named(
                &[(1, "Extended Options"), (2, "MD5 Authentication")],
                kind,
                "Unknown TLV",
            );
            say!(self, " ({kind}), length: {size}");
            let value = p.within(at + 4, size);
            match kind {
                1 => {
                    if size != 4 {
                        self.o.s(" [should be 4]");
                    }
                    let options = value.u32(0)?;
                    say!(self, "\n\t      Options: 0x{options:08x} ");
                    self.flags(options, &[(1, "LSDB resync"), (2, "Restart")]);
                }
                2 => {
                    if size != 20 {
                        self.o.s(" [should be 20]");
                    }
                    say!(self, "\n\t      Sequence number: 0x{:08x}", value.u32(0)?);
                }
                _ => {}
            }
            at += 4 + size.next_multiple_of(4);
        }
        Ok(())
    }

    fn ospf_six(&mut self, kind: u8, stated: usize, p: Part<'_>) -> Done {
        let instance = p.u8(14)?;
        if instance != 0 {
            say!(self, ", Instance {instance}");
        }
        let body = p.within(16, stated.saturating_sub(16));
        let p6 = body;
        let mut options = 0;
        match kind {
            1 => {
                options = p6.u32(4)? & 0xff_ffff;
                self.o.s("\n\tOptions ");
                self.flags(options, OPTIONS6);
                say!(
                    self,
                    "\n\t  Hello Timer {}s, Dead Timer {}s, Interface-ID ",
                    p6.u16(8)?,
                    p6.u16(10)?
                );
                self.o.ip4(p6.array(0)?);
                say!(self, ", Priority {}", p6.u8(4)?);
                let first = p6.array(12)?;
                self.o.s("\n\t  Designated Router ");
                self.o.ip4(first);
                let second = p6.array::<4>(16)?;
                if second != [0; 4] {
                    self.o.s(", Backup Designated Router ");
                    self.o.ip4(second);
                }
                if self.opt.verbose > 1 {
                    self.o.s("\n\t  Neighbor List:");
                    for at in (20..p6.len).step_by(4) {
                        let router = p6.array(at)?;
                        self.o.s("\n\t    ");
                        self.o.ip4(router);
                    }
                }
            }
            2 => {
                p6.need(12)?;
                options = p6.u32(0)? & 0xff_ffff;
                self.o.s("\n\tOptions ");
                self.flags(options, OPTIONS6);
                self.o.s(", DD Flags ");
                self.flags(u32::from(p6.u8(7)?), DESCRIPTION6);
                say!(
                    self,
                    ", MTU {}, DD-Sequence 0x{:08x}",
                    p6.u16(4)?,
                    p6.u32(8)?
                );
                if self.opt.verbose > 1 {
                    for at in (12..p6.len).step_by(20) {
                        self.state_head_six(p6, at)?;
                    }
                }
            }
            3 => {
                if self.opt.verbose > 1 {
                    for at in (0..p6.len).step_by(12) {
                        p6.need(at + 12)?;
                        self.o.s("\n\t  Advertising Router ");
                        self.o.ip4(p6.array(at + 8)?);
                        self.state_name_six(p6, at + 2)?;
                    }
                }
            }
            4 => {
                if self.opt.verbose > 1 {
                    let mut at = 4;
                    for _ in 0..p6.u32(0)? {
                        if at >= p6.len {
                            return Err(Cut);
                        }
                        at += self.state_six(p6, at)?;
                    }
                }
            }
            5 => {
                if self.opt.verbose > 1 {
                    for at in (0..p6.len).step_by(20) {
                        self.state_head_six(p6, at)?;
                    }
                }
            }
            _ => {}
        }
        if options & 0x200 != 0 && stated < p.len {
            self.local_block(
                p.within(stated, p.len - stated),
                "\n\t  LLS: checksum: ",
            )?;
        }
        Ok(())
    }

    /// The type, the scope, and the number of an advertisement. Gives the type.
    fn state_name_six(&mut self, p: Part<'_>, at: usize) -> Done<u16> {
        let kind = p.u16(at)?;
        self.o.s("\n\t    ");
        self.named(STATES6, kind & 0x1fff, "Unknown");
        say!(self, " LSA ({}), ", kind & 0x1fff);
        self.named(SCOPES, kind >> 13 & 3, "Unknown");
        self.o.s(" Scope");
        if kind & 0x8000 != 0 {
            self.o.s(", transitive");
        }
        self.o.s(", LSA-ID ");
        self.o.ip4(p.array(at + 2)?);
        Ok(kind)
    }
    fn state_head_six(&mut self, p: Part<'_>, at: usize) -> Done<(u16, usize)> {
        p.need(at + 20)?;
        let length = p.size(at + 18)?;
        if length < 20 {
            say!(self, "\n\t\t  Bogus length {length} < header (20)");
            return Err(Cut);
        }
        self.o.s("\n\t  Advertising Router ");
        self.o.ip4(p.array(at + 8)?);
        say!(
            self,
            ", seq 0x{:08x}, age {}s, length {}",
            p.u32(at + 12)?,
            p.u16(at)?,
            length.saturating_sub(20)
        );
        let kind = self.state_name_six(p, at + 2)?;
        Ok((kind, length - 20))
    }

    fn state_six(&mut self, whole: Part<'_>, start: usize) -> Done<usize> {
        let (kind, size) = self.state_head_six(whole, start)?;
        let p = whole.within(start + 20, size);
        match kind {
            0x2001 => {
                self.o.s("\n\t      Options ");
                self.flags(p.u32(0)? & 0xff_ffff, OPTIONS6);
                self.o.s(", RLA-Flags ");
                self.flags(u32::from(p.u8(0)?), ROUTER6);
                for at in (4..size).step_by(16) {
                    p.need(at + 16)?;
                    let which = p.u8(at)?;
                    self.o.s("\n\t      ");
                    match which {
                        1 => self.o.s("Neighbor Router-ID "),
                        2 => self.o.s("Neighbor Network-ID "),
                        4 => self.o.s("Virtual Link: Neighbor Router-ID "),
                        _ => {
                            say!(self, "Unknown Router Links Type 0x{which:02x}");
                            break;
                        }
                    }
                    self.o.ip4(p.array(at + 12)?);
                    self.o.s("\n\t      Neighbor Interface-ID ");
                    self.o.ip4(p.array(at + 8)?);
                    self.o.s(", Interface ");
                    self.o.ip4(p.array(at + 4)?);
                    say!(self, ", metric {}", p.u16(at + 2)?);
                }
            }
            0x2002 => {
                self.o.s("\n\t      Options ");
                self.flags(p.u32(0)? & 0xff_ffff, OPTIONS6);
                self.o.s("\n\t      Connected Routers:");
                for at in (4..size).step_by(4) {
                    let router = p.array(at)?;
                    self.o.s("\n\t\t");
                    self.o.ip4(router);
                }
            }
            0x2003 => {
                say!(self, ", metric {}", p.u32(0)? & 0xff_ffff);
                let mut at = 4;
                while at < size {
                    at += self.prefix_six(p, at)?;
                }
            }
            0x4005 => {
                let flags = p.u32(0)?;
                self.o.s("\n\t     Flags ");
                self.flags(
                    flags,
                    &[
                        (0x0200_0000, "Forwarding"),
                        (0x0100_0000, "Tag"),
                    ],
                );
                say!(self, " metric {}", flags & 0xff_ffff);
                if size <= 4 {
                    return Ok(size + 20);
                }
                let linked = p.u16(6)?;
                let mut at = 4 + self.prefix_six(p, 4)?;
                if flags & 0x0200_0000 != 0 {
                    self.o.s(" forward ");
                    self.o.ip6(&p.array(at)?);
                    at += 16;
                }
                if flags & 0x0100_0000 != 0 {
                    self.o.s(" tag ");
                    self.o.ip4(p.array(at)?);
                    at += 4;
                }
                if linked != 0 {
                    self.o.s(" Ref-LS-ID ");
                    self.o.ip4(p.array(at)?);
                }
            }
            0x0008 => {
                self.o.s("\n\t      Options ");
                self.flags(p.u32(0)? & 0xff_ffff, OPTIONS6);
                say!(self, "\n\t      Priority {}, Link-local address ", p.u8(0)?);
                self.o.ip6(&p.array(4)?);
                let count = p.u32(20)?;
                say!(self, ", Prefixes {count}:");
                self.prefixes_six(p, 24, count)?;
            }
            0x2009 => {
                self.state_name_six(p, 2)?;
                let count = p.u16(0)?;
                say!(self, "\n\t      Prefixes {count}:");
                self.prefixes_six(p, 12, u32::from(count))?;
            }
            _ => {
                self.dump_under("\n\t      ", p, size);
                p.need(size)?;
            }
        }
        Ok(size + 20)
    }
    fn prefixes_six(&mut self, p: Part<'_>, from: usize, count: u32) -> Done {
        let mut at = from;
        for _ in 0..count {
            if at >= p.len {
                return Err(Cut);
            }
            at += self.prefix_six(p, at)?;
        }
        Ok(())
    }
    /// A prefix has whole words. Gives its length.
    fn prefix_six(&mut self, p: Part<'_>, at: usize) -> Done<usize> {
        let (bits, options) = (usize::from(p.u8(at)?), p.u8(at + 1)?);
        let metric = p.u16(at + 2)?;
        let size = bits.div_ceil(32) * 4;
        if size > 16 {
            say!(self, " [bogus LSA prefix length]");
            return Err(Cut);
        }
        let mut address = [0; 16];
        address[..size].copy_from_slice(p.get(at + 4, size)?);
        self.o.s("\n\t\t");
        self.o.ip6(&address);
        say!(self, "/{bits}");
        if options != 0 {
            self.o.s(", Options ");
            self.flags(u32::from(options), PREFIX);
        }
        say!(self, ", metric {metric}");
        Ok(4 + size)
    }
}

/// A rate in bytes for each second, as millions of bits.
pub(super) fn rate(p: Part<'_>, at: usize) -> Done<f64> {
    Ok(f64::from(
        f32::from_be_bytes(p.array(at)?) * 8.0 / 1_000_000.0,
    ))
}
