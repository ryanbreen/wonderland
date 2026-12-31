//! IS-IS (RFC 1142 and RFC 1195), with what later documents gave it: wide metrics (RFC 5305), IPv6 (RFC 5308), many
//! topologies (RFC 5120), shortest path bridging (RFC 6329), and segment routing (RFC 8667).
use super::{
    link::OUIS,
    ospf::{rate, ENCODINGS, PROTECTION, SWITCHING},
    *,
};

/// The protocols of the network layer, by the first byte of their packets.
const LAYERS: &[(u32, &str)] = &[
    (0x00, "NULL"),
    (0x08, "Q.933"),
    (0x09, "LMI"),
    (0x80, "SNAP"),
    (0x81, "CLNP"),
    (0x82, "ES-IS"),
    (0x83, "IS-IS"),
    (0x84, "CONS"),
    (0x85, "IDRP"),
    (0x8a, "X25 ES-IS"),
    (0x8e, "IPv6"),
    (0xb1, "FRF.15"),
    (0xc1, "ISIS_SPB"),
    (0xcc, "IPv4"),
    (0xcf, "PPP"),
];
/// The packets: their number, their name, and the length of their fixed part.
const KINDS: [(u8, &str, usize); 9] = [
    (15, "L1 Lan IIH", 27),
    (16, "L2 Lan IIH", 27),
    (17, "p2p IIH", 20),
    (18, "L1 LSP", 27),
    (20, "L2 LSP", 27),
    (24, "L1 CSNP", 33),
    (25, "L2 CSNP", 33),
    (26, "L1 PSNP", 17),
    (27, "L2 PSNP", 17),
];
const PARTS: &[(u32, &str)] = &[
    (1, "Area address(es)"),
    (2, "IS Reachability"),
    (3, "ES Neighbor(s)"),
    (4, "Partition DIS"),
    (5, "Prefix Neighbors"),
    (6, "IS Neighbor(s)"),
    (7, "Instance Identifier"),
    (8, "Padding"),
    (9, "LSP entries"),
    (10, "Authentication"),
    (12, "Checksum"),
    (13, "Purge Originator Identifier"),
    (14, "LSP Buffersize"),
    (22, "Extended IS Reachability"),
    (24, "IS Alias ID"),
    (42, "DECnet Phase IV"),
    (66, "Lucent Proprietary"),
    (128, "IPv4 Internal Reachability"),
    (129, "Protocols supported"),
    (130, "IPv4 External Reachability"),
    (131, "Inter-Domain Information Type"),
    (132, "IPv4 Interface address(es)"),
    (133, "IPv4 authentication (deprecated)"),
    (134, "Traffic Engineering Router ID"),
    (135, "Extended IPv4 Reachability"),
    (137, "Hostname"),
    (138, "Shared Risk Link Group"),
    (143, "Multi-Topology-Aware Port Capability"),
    (144, "Multi-Topology Capability"),
    (176, "Nortel Proprietary"),
    (177, "Nortel Proprietary"),
    (211, "Restart Signaling"),
    (222, "Multi Topology IS Reachability"),
    (229, "Multi Topology"),
    (232, "IPv6 Interface address(es)"),
    (235, "Multi-Topology IPv4 Reachability"),
    (236, "IPv6 reachability"),
    (237, "Multi-Topology IP6 Reachability"),
    (240, "Point-to-point Adjacency State"),
    (241, "Hello PDU Sequence Number"),
    (242, "IS-IS Router Capability"),
    (250, "Vendor Private"),
];
/// What a link to a neighbor can say of itself.
const LINK: &[(u32, &str)] = &[
    (3, "Administrative groups"),
    (4, "Link Local/Remote Identifier"),
    (5, "Link Remote Identifier"),
    (6, "IPv4 interface address"),
    (8, "IPv4 neighbor address"),
    (9, "Maximum link bandwidth"),
    (10, "Reservable link bandwidth"),
    (11, "Unreserved bandwidth"),
    (12, "Bandwidth Constraints (old)"),
    (18, "Traffic Engineering Metric"),
    (19, "Link Attribute"),
    (20, "Link Protection Type"),
    (21, "Interface Switching Capability"),
    (22, "Bandwidth Constraints"),
    (29, "SPB Metric"),
    (31, "Adjacency Segment Identifier"),
    (32, "LAN Adjacency Segment Identifier"),
    (250, "Reserved for cisco specific extensions"),
    (251, "Reserved for cisco specific extensions"),
    (252, "Reserved for cisco specific extensions"),
    (253, "Reserved for cisco specific extensions"),
    (254, "Reserved for cisco specific extensions"),
    (255, "Reserved for future expansion"),
];
const PREFIX: &[(u32, &str)] = &[
    (1, "32-Bit Administrative tag"),
    (2, "64-Bit Administrative tag"),
    (3, "Prefix SID"),
];
const PORT: &[(u32, &str)] = &[(4, "SPB MCID"), (5, "SPB Digest"), (6, "SPB BVID")];
const BRIDGE: &[(u32, &str)] = &[
    (1, "SPB Instance"),
    (3, "SPBM Service Identifier and Unicast Address"),
];

type Line = &'static str;

impl Show {
    /// A packet that starts with the number of its protocol (ISO 9577).
    pub(super) fn iso(&mut self, p: Part<'_>) -> Done {
        self.proto = "isoclns";
        let layer = p.u8(0)?;
        let known = matches!(layer, 0x83 | 0x8e | 0xcc);
        if self.opt.ether || !known {
            say!(self, "OSI NLPID ");
            self.named(LAYERS, layer, "Unknown");
            say!(self, " (0x{layer:02x}): ");
        }
        match layer {
            0x83 => return self.isis(p),
            0x8e => return self.ipv6(p.skip(1)),
            0xcc => return self.ipv4(p.skip(1)),
            _ => {}
        }
        say!(self, "length: {}", p.len);
        self.dump_under("\n\t", p, p.len);
        Ok(())
    }

    fn isis(&mut self, p: Part<'_>) -> Done {
        self.proto = "isis";
        let comma = if self.opt.ether { "" } else { ", " };
        if !self.opt.ether {
            self.o.s("IS-IS");
        }
        p.need(8)?;
        let [_, fixed, version, ids, kind, again, _, areas] = p.array(0)?;
        let fixed = usize::from(fixed);
        let wrong = if version != 1 || again != 1 {
            Some(format!("version {} is not supported", if version != 1 { version } else { again }))
        } else if !matches!(ids, 0 | 6) {
            Some(format!("system IDs of {ids} bytes are not supported"))
        } else if areas == 255 {
            Some("255 areas".to_owned())
        } else if fixed < 8 || fixed > p.len {
            Some(format!("header length {fixed} (invalid)"))
        } else {
            None
        };
        if let Some(wrong) = wrong {
            say!(self, "{comma}{wrong}");
            self.dump_under("\n\t", p, p.len);
            return Ok(());
        }
        let known = KINDS.iter().find(|known| known.0 == kind);
        if self.opt.verbose == 0 {
            match known {
                Some((_, name, size)) if *size == fixed => {
                    say!(self, "{comma}{name}");
                    p.need(fixed)?;
                    self.isis_line(kind, p)?;
                }
                Some((_, name, size)) => {
                    say!(self, "{comma}{name}, header length {fixed} should be {size} (invalid)");
                }
                None => say!(self, "{comma}unknown PDU-Type {kind}"),
            }
            say!(self, ", length {}", p.len);
            return Ok(());
        }
        say!(self, "{comma}length {}\n\t", p.len);
        match known {
            Some((_, name, _)) => self.o.s(name),
            None => say!(self, "unknown, type {kind}"),
        }
        say!(self, ", hlen: {fixed}, v: 1, pdu-v: 1, sys-id-len: 6 ({ids})");
        say!(self, ", max-area: {} ({areas})", if areas == 0 { 3 } else { areas });
        let Some((_, _, size)) = known else {
            self.dump_under("\n\t", p, p.len);
            return Ok(());
        };
        if self.opt.verbose > 1 {
            self.dump_under("\n\t", p, 8);
        }
        if *size != fixed {
            say!(self, ", header length {fixed} should be {size} (invalid)");
            self.dump_under("\n\t", p, p.len);
            return Ok(());
        }
        let stated = p.size(if kind < 18 { 17 } else { 8 })?;
        self.isis_header(kind, p.limit(stated.max(fixed)), stated)?;
        if stated < fixed {
            say!(self, " [packet length {stated} < {fixed}]");
            return self.invalid();
        }
        if self.opt.verbose > 1 {
            self.dump_under("\n\t  ", p.skip(8), fixed - 8);
        }
        let whole = p.limit(stated);
        let mut at = fixed;
        while at < whole.len {
            let (part, size) = (whole.u8(at)?, usize::from(whole.u8(at + 1)?));
            self.o.s("\n\t    ");
            self.named(PARTS, part, "unknown");
            say!(self, " TLV #{part}, length: {size}");
            if at + 2 + size > whole.len {
                return self.invalid_in(whole);
            }
            let value = whole.slice(at + 2, size);
            value.need(size)?;
            self.isis_part(part, value, whole, at + 2)?;
            if self.opt.verbose > 1 {
                self.dump_under("\n\t      ", value, size);
            }
            at += 2 + size;
        }
        Ok(())
    }

    /// The fields of a line without `-v`.
    fn isis_line(&mut self, kind: u8, p: Part<'_>) -> Done {
        match kind {
            18 | 20 => {
                self.o.s(", lsp-id ");
                self.isis_id(p.get(12, 8)?);
                say!(self, ", seq 0x{:08x}, lifetime {:5}s", p.u32(20)?, p.u16(10)?);
            }
            24..=27 => {
                self.o.s(", src-id ");
                self.isis_id(p.get(10, 7)?);
            }
            _ => {
                self.o.s(", src-id ");
                self.isis_id(p.get(9, 6)?);
                if kind != 17 {
                    self.o.s(", lan-id ");
                    self.isis_id(p.get(20, 7)?);
                    say!(self, ", prio {}", p.u8(19)?);
                }
            }
        }
        Ok(())
    }
    /// The fixed part behind what all packets have.
    fn isis_header(&mut self, kind: u8, p: Part<'_>, stated: usize) -> Done {
        const LEVELS: &[(u32, &str)] = &[
            (1, "Level 1 only"),
            (2, "Level 2 only"),
            (3, "Level 1, Level 2"),
        ];
        const LIFE: Line = "\n\t  ";
        match kind {
            18 | 20 => {
                let id = p.get(12, 8)?;
                say!(self, "{LIFE}lsp-id: ");
                self.isis_id(id);
                say!(self, ", seq: 0x{:08x}, lifetime: {:5}s", p.u32(20)?, p.u16(10)?);
                let said = p.u16(24)?;
                say!(self, "{LIFE}chksum: 0x{said:04x}");
                self.isis_sum(p.skip(12), 12, said, stated >= p.len);
                let flags = p.u8(26)?;
                say!(self, ", PDU length: {stated}, Flags: [ ");
                if flags & 4 != 0 {
                    self.o.s("Overload bit set, ");
                }
                if flags & 0x78 != 0 {
                    for (bit, name) in [(8, "default"), (16, "delay"), (32, "expense"), (64, "error")] {
                        if flags & bit != 0 {
                            say!(self, "{name} ");
                        }
                    }
                    self.o.s("ATT bit set, ");
                }
                if flags & 0x80 != 0 {
                    self.o.s("P bit set, ");
                }
                match flags & 3 {
                    1 => self.o.s("L1 IS ]"),
                    3 => self.o.s("L2 IS ]"),
                    kind => say!(self, "Unused 0x{kind:x} (invalid) ]"),
                }
            }
            24..=27 => {
                let id = p.get(10, 7)?;
                say!(self, "{LIFE}source-id:    ");
                self.isis_id(id);
                say!(self, ", PDU length: {stated}");
                if kind < 26 {
                    let (start, end) = (p.get(17, 8)?, p.get(25, 8)?);
                    say!(self, "{LIFE}start lsp-id: ");
                    self.isis_id(start);
                    say!(self, "{LIFE}end lsp-id:   ");
                    self.isis_id(end);
                }
            }
            _ => {
                let id = p.get(9, 6)?;
                say!(self, "{LIFE}source-id: ");
                self.isis_id(id);
                let gap = if kind == 17 { "" } else { " " };
                say!(self, ", {gap}holding time: {}s, Flags: [", p.u16(15)?);
                let level = p.u8(8)?;
                match name_of(LEVELS, level.into()) {
                    Some(name) => self.o.s(name),
                    None => say!(self, "unknown circuit type 0x{level:02x}"),
                }
                self.o.c(b']');
                if kind == 17 {
                    say!(self, "{LIFE}circuit-id: 0x{:02x}", p.u8(19)?);
                } else {
                    let id = p.get(20, 7)?;
                    say!(self, "{LIFE}lan-id:    ");
                    self.isis_id(id);
                    say!(self, ", Priority: {}", p.u8(19)?);
                }
                say!(self, ", PDU length: {stated}");
            }
        }
        Ok(())
    }

    /// The name of a system, with the number of its circuit and that of a fragment where they are there.
    fn isis_id(&mut self, id: &[u8]) {
        for (i, byte) in id.iter().enumerate() {
            match i {
                2 | 4 | 6 => self.o.c(b'.'),
                7 => self.o.c(b'-'),
                _ => {}
            }
            self.o.hex2(*byte);
        }
    }
    /// An address of the network layer (ISO 8348), as its first byte and groups of two.
    fn iso_address(&mut self, address: &[u8]) {
        for (i, byte) in address.iter().enumerate() {
            if i % 2 == 1 {
                self.o.c(b'.');
            }
            self.o.hex2(*byte);
        }
    }
    /// Whether the sum of ISO 8473 at a place of these bytes is right.
    fn isis_sum(&mut self, p: Part<'_>, at: usize, said: u16, whole: bool) {
        if said == 0 || !whole || p.d.len() < p.len || at + 2 > p.len {
            return self.o.s(" (unverified)");
        }
        let (mut low, mut high) = (0u32, 0u32);
        for (i, &byte) in p.d.iter().enumerate() {
            if i != at && i != at + 1 {
                low += u32::from(byte);
            }
            low %= 255;
            high = (high + low) % 255;
        }
        let behind = ((p.len - at - 1) % 255) as u32;
        let first = (behind * low + 255 - high) % 255;
        let second = (high + 255 * 255 - (behind + 1) * low % 255) % 255;
        let filled = |sum: u32| if sum == 0 { 255 } else { sum };
        let right = filled(first) << 8 | filled(second);
        // A zero and 255 are the same here.
        let same = |a: u32, b: u32| a % 255 == b % 255;
        let said = u32::from(said);
        if same(said >> 8, right >> 8) && same(said & 255, right & 255) {
            self.o.s(" (correct)");
        } else {
            say!(self, " (incorrect should be 0x{right:04x})");
        }
    }

    /// One of the four metrics that RFC 1195 has: how far, and whether the way leaves the domain.
    fn isis_metric(&mut self, value: u8) {
        let kind = if value & 0x40 != 0 { "External" } else { "Internal" };
        say!(self, "{}, {kind}", value & 0x3f);
    }
    /// The metrics besides the first, of which each says whether it is there.
    fn isis_metrics(&mut self, p: Part<'_>, line: &str) -> Done {
        for (at, name) in [(1, "Delay"), (2, "Expense"), (3, "Error")] {
            let value = p.u8(at)?;
            if value & 0x80 == 0 {
                say!(self, "{line}{name} Metric: ");
                self.isis_metric(value);
            }
        }
        Ok(())
    }
    /// Bytes that are only shown as they are. With `-vv` the whole part follows.
    fn isis_bytes(&mut self, indent: &str, p: Part<'_>) {
        if self.opt.verbose == 1 {
            self.dump_under(indent, p, p.len);
        }
    }

    /// One part, whose bytes are all there. `at` is where it starts in the packet.
    fn isis_part(&mut self, kind: u8, p: Part<'_>, whole: Part<'_>, at: usize) -> Done {
        const LINE: Line = "\n\t      ";
        let mut rest = p;
        match kind {
            1 => {
                while rest.len > 0 {
                    let size = usize::from(rest.u8(0)?);
                    say!(self, "{LINE}Area address (length: {size}): ");
                    if size == 0 || size > 20 || size >= rest.len {
                        return self.invalid();
                    }
                    self.iso_address(rest.get(1, size)?);
                    rest = rest.skip(1 + size);
                }
            }
            2 => {
                if p.len > 0 {
                    self.o.s(LINE);
                    self.o.s(if p.u8(0)? == 0 { "IsNotVirtual" } else { "IsVirtual" });
                }
                rest = p.skip(1);
                while rest.len >= 11 {
                    say!(self, "{LINE}IS Neighbor: ");
                    self.isis_id(rest.get(4, 7)?);
                    self.o.s(", Default Metric: ");
                    self.isis_metric(rest.u8(0)?);
                    self.isis_metrics(rest, "\n\t\t  ")?;
                    rest = rest.skip(11);
                }
            }
            3 if p.len >= 10 => {
                say!(self, "{LINE}ES Neighbor: ");
                self.isis_id(p.get(4, 6)?);
                self.o.s(", Default Metric: ");
                self.isis_metric(p.u8(0)?);
                self.isis_metrics(p, "\n\t\t  ")?;
                rest = p.skip(10);
                while rest.len >= 6 {
                    say!(self, "{LINE}ES Neighbor: ");
                    self.isis_id(rest.get(0, 6)?);
                    rest = rest.skip(6);
                }
            }
            4 => {
                while rest.len >= 6 {
                    self.o.s(LINE);
                    self.isis_id(rest.get(0, 6)?);
                    rest = rest.skip(6);
                }
            }
            5 if p.len >= 4 => {
                say!(self, "{LINE}Metric Block, Default Metric: ");
                self.isis_metric(p.u8(0)?);
                self.isis_metrics(p, "\n\t\t  ")?;
                rest = p.skip(4);
                while rest.len > 0 {
                    // The length counts halves of bytes.
                    let halves = usize::from(rest.u8(0)?);
                    let size = halves.div_ceil(2);
                    if size >= rest.len {
                        return self.invalid();
                    }
                    self.o.s("\n\t\tAddress: ");
                    self.iso_address(rest.get(1, size)?);
                    say!(self, "/{}", 4 * halves);
                    rest = rest.skip(1 + size);
                }
            }
            6 => {
                while rest.len >= 6 {
                    say!(self, "{LINE}SNPA: ");
                    self.isis_id(rest.get(0, 6)?);
                    rest = rest.skip(6);
                }
            }
            7 if p.len >= 4 => {
                say!(self, "{LINE}Instance ID: {}, ITIDs({}): ", p.u16(0)?, (p.len - 2) / 2);
                for at in (2..p.len - 1).step_by(2) {
                    if at > 2 {
                        self.o.s(", ");
                    }
                    self.o.dec(p.u16(at)?);
                }
            }
            9 => {
                while rest.len >= 16 {
                    say!(self, "{LINE}lsp-id: ");
                    self.isis_id(rest.get(2, 8)?);
                    say!(self, ", seq: 0x{:08x}, lifetime: {:5}s", rest.u32(10)?, rest.u16(0)?);
                    say!(self, ", chksum: 0x{:04x}", rest.u16(14)?);
                    rest = rest.skip(16);
                }
            }
            10 if p.len > 0 => self.isis_password(p, whole, at)?,
            12 if p.len >= 2 => {
                let said = p.u16(0)?;
                say!(self, "{LINE}checksum: 0x{said:04x} ");
                self.isis_sum(whole, at, said, true);
            }
            13 => {
                for (i, who) in ["Purge Originator", "Received from"].into_iter().enumerate() {
                    if p.len >= 7 + 6 * i && usize::from(p.u8(0)?) > i {
                        say!(self, "{LINE}{who} System-ID: ");
                        self.isis_id(p.get(1 + 6 * i, 6)?);
                    }
                }
            }
            14 if p.len >= 2 => say!(self, "{LINE}LSP Buffersize: {}", p.u16(0)?),
            22 | 24 | 222 => {
                if kind == 222 {
                    rest = self.isis_topology(p)?;
                }
                while rest.len > 0 {
                    rest = self.isis_neighbor(rest, kind != 24)?;
                }
            }
            128 | 130 => {
                while rest.len >= 12 {
                    let (address, mask) = (rest.array(4)?, rest.u32(8)?);
                    self.o.s(LINE);
                    if mask.leading_ones() + mask.trailing_zeros() == 32 || mask == 0 {
                        self.isis_prefix(address, mask.leading_ones());
                    } else {
                        self.o.s("IPv4 prefix: ");
                        self.o.ip4(address);
                        self.o.s(" mask ");
                        self.o.ip4(mask.to_be_bytes());
                    }
                    let metric = rest.u8(0)?;
                    self.isis_way(metric & 0x80 != 0);
                    self.isis_metric(metric);
                    self.isis_metrics(rest, "\n\t        ")?;
                    rest = rest.skip(12);
                }
                if rest.len > 0 {
                    return self.invalid();
                }
            }
            129 => {
                say!(self, "{LINE}NLPID(s): ");
                for (i, &layer) in p.d.iter().enumerate() {
                    if i > 0 {
                        self.o.s(", ");
                    }
                    self.named(LAYERS, layer, "unknown");
                    say!(self, " (0x{layer:02x})");
                }
            }
            131 if p.len > 0 => {
                say!(self, "{LINE}Inter-Domain Information Type: ");
                let kind = p.u8(0)?;
                match kind {
                    0 => self.o.s("Reserved"),
                    1 => self.o.s("Routing-Domain Specific"),
                    2 if p.len > 2 => {
                        say!(self, "AS Number Tag, AS Number: {}", p.u16(1)?);
                        return Ok(());
                    }
                    2 => self.o.s("AS Number Tag"),
                    _ => say!(self, "Unknown (0x{kind:02x})"),
                }
                self.isis_bytes(LINE, p.skip(1));
            }
            132 | 134 => {
                while rest.len >= 4 {
                    self.o.s(LINE);
                    self.o.s(if kind == 132 { "IPv4 interface address: " } else { "Traffic Engineering Router ID: " });
                    self.ip4(rest.array(0)?);
                    rest = rest.skip(if kind == 132 { 4 } else { rest.len });
                }
            }
            135 | 235 | 236 | 237 => {
                if matches!(kind, 235 | 237) {
                    rest = self.isis_topology(p)?;
                }
                while rest.len > 0 {
                    rest = self.isis_network(rest, kind >= 236)?;
                }
            }
            137 => {
                say!(self, "{LINE}Hostname: ");
                self.o.text(p.d);
            }
            138 if p.len >= 8 => {
                say!(self, "{LINE}IS Neighbor: ");
                self.isis_id(p.get(0, 7)?);
                let numbered = p.u8(7)? & 1 != 0;
                say!(self, ", Flags: [{}numbered]", if numbered { "" } else { "un" });
                for (at, name) in [(8, "interface"), (12, "neighbor")] {
                    if p.len >= at + 4 {
                        say!(self, "{LINE}IPv4 {name} address: ");
                        self.ip4(p.array(at)?);
                    }
                }
                rest = p.skip(16);
                while rest.len >= 4 {
                    say!(self, "{LINE}Link-ID: 0x{:08x}", rest.u32(0)?);
                    rest = rest.skip(4);
                }
            }
            143 if p.len >= 2 => {
                const LINE: Line = "\n\t       ";
                let topology = p.u16(0)?;
                say!(self, "{LINE}RES: {}, MTID(s): {}", topology >> 12, topology & 0xfff);
                self.isis_values(p.skip(2), PORT, LINE, Self::isis_port)?;
            }
            144 if p.len >= 2 => {
                let topology = p.u16(0)?;
                say!(self, "{LINE}O: {}, RES: {}", topology >> 15, topology >> 12 & 7);
                say!(self, ", MTID(s): {}", topology & 0xfff);
                self.isis_values(p.skip(2), BRIDGE, LINE, Self::isis_bridge)?;
            }
            211 if p.len > 0 => {
                say!(self, "{LINE}Flags ");
                self.flags(
                    p.u8(0)?.into(),
                    &[
                        (1, "Restart Request"),
                        (2, "Restart Acknowledgement"),
                        (4, "Suppress adjacency advertisement"),
                    ],
                );
                if p.len >= 3 {
                    say!(self, ", Remaining holding time {}s", p.u16(1)?);
                }
                if p.len == 9 {
                    self.o.s(", for ");
                    self.isis_id(p.get(3, 6)?);
                }
            }
            229 => {
                while rest.len > 0 {
                    rest = self.isis_topology(rest)?;
                }
            }
            232 => {
                while rest.len >= 16 {
                    say!(self, "{LINE}IPv6 interface address: ");
                    self.ip6(rest.array(0)?);
                    rest = rest.skip(16);
                }
            }
            240 if p.len > 0 => {
                let state = p.u8(0)?;
                say!(self, "{LINE}Adjacency State: ");
                self.named(&[(0, "Up"), (1, "Initializing"), (2, "Down")], state, "unknown");
                say!(self, " ({state})");
                if p.len >= 5 {
                    say!(self, "{LINE}Extended Local circuit-ID: 0x{:08x}", p.u32(1)?);
                }
                if p.len >= 11 {
                    say!(self, "{LINE}Neighbor System-ID: ");
                    self.isis_id(p.get(5, 6)?);
                }
                if p.len >= 15 {
                    say!(self, "{LINE}Neighbor Extended Local circuit-ID: 0x{:08x}", p.u32(11)?);
                }
            }
            241 if p.len >= 4 => say!(self, "{LINE}Sequence number: {}", p.u32(0)?),
            242 => {
                if p.len < 5 {
                    return self.invalid();
                }
                say!(self, "{LINE}Router-ID ");
                self.ip4(p.array(0)?);
                self.o.s(", Flags ");
                self.flags(p.u8(4)?.into(), &[(1, "S bit"), (2, "D bit")]);
                self.isis_values(p.skip(5), &[(2, "SR-Capabilities")], "\n\t\t", Self::isis_ability)?;
            }
            250 if p.len >= 3 => {
                let vendor = p.u24(0)?;
                say!(self, "{LINE}Vendor: ");
                self.named(OUIS, vendor, "Unknown");
                say!(self, " ({vendor})");
                self.isis_bytes("\n\t\t", p.skip(3));
            }
            3 | 5 | 7 | 8 | 10 | 12 | 14 | 131 | 138 | 143 | 144 | 211 | 240 | 241 | 250 => {}
            _ => self.isis_bytes("\n\t\t", p),
        }
        Ok(())
    }

    /// How a packet proves who sent it. A password is shown, as it is in the packet for all to see.
    fn isis_password(&mut self, p: Part<'_>, whole: Part<'_>, at: usize) -> Done {
        self.o.s("\n\t      ");
        let value = p.skip(1);
        match p.u8(0)? {
            1 => {
                self.o.s("simple text password: ");
                self.word(value.d);
            }
            54 => {
                self.o.s("HMAC-MD5 password: ");
                self.o.hexes(value.d);
                if value.len != 16 {
                    return self.invalid();
                }
                let mut pdu = whole.d.to_vec();
                if pdu.len() == whole.len {
                    // What is 0 where the digest is made (RFC 5304, section 2).
                    pdu[at + 1..at + 17].fill(0);
                    if matches!(pdu[4] & 31, 18 | 20) {
                        pdu[10..12].fill(0);
                        pdu[24..26].fill(0);
                    }
                }
                let proven = if pdu.len() == whole.len {
                    self.proven(value.d, &[&pdu])
                } else {
                    None
                };
                match proven {
                    None => self.o.s(" (unchecked)"),
                    Some(Ok(())) => self.o.s(" (valid)"),
                    Some(Err(right)) => {
                        self.o.c(b' ');
                        self.o.hexes(&right);
                        self.invalid()?;
                    }
                }
            }
            3 if value.len >= 2 => {
                say!(self, "Generic Crypto key-id: {}, password: ", value.u16(0)?);
                self.o.hexes(value.skip(2).d);
            }
            kind => {
                match kind {
                    3 => self.o.s("Generic Crypto"),
                    255 => self.o.s("Routing Domain private password: "),
                    _ => say!(self, "unknown Authentication type 0x{kind:02x}: "),
                }
                self.isis_bytes("\n\t\t  ", value);
            }
        }
        Ok(())
    }

    /// The topology that the rest of a part is about (RFC 5120).
    fn isis_topology<'a>(&mut self, p: Part<'a>) -> Done<Part<'a>> {
        if p.len < 2 {
            self.invalid()?;
            return Ok(p.limit(0));
        }
        let (value, number) = (p.u16(0)?, p.u16(0)? & 0xfff);
        self.o.s("\n\t      ");
        self.o.s(match number {
            0 => "IPv4 unicast",
            1 => "In-Band Management",
            2 => "IPv6 unicast",
            3 => "Multicast",
            4..=3995 => "Reserved for IETF Consensus",
            _ => "Development, Experimental or Proprietary",
        });
        say!(self, " Topology (0x{number:03x}), Flags: ");
        self.flags(value.into(), &[(0x4000, "ATT bit set"), (0x8000, "Overload bit set")]);
        Ok(p.skip(2))
    }

    /// Parts inside of a part, each with a number and a length of one byte.
    fn isis_values(
        &mut self,
        mut p: Part<'_>,
        names: &[(u32, &str)],
        line: &str,
        show: fn(&mut Self, u8, Part<'_>) -> Done,
    ) -> Done {
        while p.len > 0 {
            if p.len < 2 {
                return self.invalid();
            }
            let (kind, size) = (p.u8(0)?, usize::from(p.u8(1)?));
            self.o.s(line);
            self.named(names, kind, "unknown");
            say!(self, " subTLV #{kind}, length: {size}");
            if size + 2 > p.len {
                return self.invalid();
            }
            show(self, kind, p.slice(2, size))?;
            p = p.skip(2 + size);
        }
        Ok(())
    }

    /// A neighbor with its metric and what is known of the link to it (RFC 5305), and what follows it.
    fn isis_neighbor<'a>(&mut self, p: Part<'a>, metric: bool) -> Done<Part<'a>> {
        let head = if metric { 11 } else { 8 };
        if p.len < head {
            self.invalid()?;
            return Ok(p.limit(0));
        }
        self.o.s("\n\t      IS Neighbor: ");
        self.isis_id(p.get(0, 7)?);
        if metric {
            say!(self, ", Metric: {}", p.u24(7)?);
        }
        let size = usize::from(p.u8(head - 1)?);
        if size == 0 {
            self.o.s(", no sub-TLVs present");
            return Ok(p.skip(head));
        }
        say!(self, ", sub-TLVs present ({size})");
        if head + size > p.len {
            self.invalid()?;
            return Ok(p.limit(0));
        }
        self.isis_values(p.slice(head, size), LINK, "\n\t        ", Self::isis_link)?;
        Ok(p.skip(head + size))
    }

    fn isis_link(&mut self, kind: u8, p: Part<'_>) -> Done {
        const LINE: Line = "\n\t          ";
        match kind {
            3..=5 if p.len >= 4 => {
                say!(self, ", 0x{:08x}", p.u32(0)?);
                if p.len == 8 {
                    say!(self, ", 0x{:08x}", p.u32(4)?);
                }
            }
            6 | 8 if p.len >= 4 => {
                self.o.s(", ");
                self.ip4(p.array(0)?);
            }
            9 | 10 if p.len >= 4 => say!(self, ", {:.3} Mbps", rate(p, 0)?),
            11 if p.len >= 32 => {
                for class in 0..8 {
                    say!(self, "{LINE}TE-Class {class}: {:.3} Mbps", rate(p, 4 * class)?);
                }
            }
            12 | 22 if p.len > 0 => {
                // Three bytes are reserved behind the model (RFC 4124, section 5.1).
                let model = p.u8(0)?;
                self.o.s("\n\t        Bandwidth Constraints Model ID: ");
                self.named(&[(0, "Russian dolls"), (1, "Maximum allocation")], model, "unknown");
                say!(self, " ({model})");
                for (class, at) in (4..p.len.saturating_sub(3)).step_by(4).enumerate() {
                    say!(self, "{LINE}Bandwidth constraint CT{class}: {:.3} Mbps", rate(p, at)?);
                }
            }
            18 if p.len >= 3 => say!(self, ", {}", p.u24(0)?),
            19 if p.len == 2 => {
                let value = p.u16(0)?;
                self.o.s(", [ ");
                if value & 7 == 0 {
                    self.o.s("Unknown");
                } else {
                    self.bits(
                        value.into(),
                        &[
                            (1, "Local Protection Available"),
                            (2, "Link excluded from local protection path"),
                            (4, "Local maintenance required"),
                        ],
                    );
                }
                say!(self, " ] (0x{value:04x})");
            }
            20 if p.len >= 2 => {
                let kinds = u32::from(p.u8(0)?);
                self.o.s(", ");
                if kinds & 0x3f != 0 {
                    self.bits(kinds, PROTECTION);
                    self.o.s(", ");
                }
                for bit in [0x40, 0x80] {
                    if kinds & bit != 0 {
                        self.o.s("Reserved, ");
                    }
                }
                say!(self, "Priority {}", p.u8(1)?);
            }
            21 if p.len >= 36 => {
                let kind = p.u8(0)?;
                say!(self, "{LINE}Interface Switching Capability:");
                self.named(SWITCHING, kind, "Unknown");
                self.o.s(", LSP Encoding: ");
                self.named(ENCODINGS, p.u8(1)?, "Unknown");
                say!(self, "{LINE}Max LSP Bandwidth:");
                for level in 0..8 {
                    say!(self, "{LINE}  priority level {level}: {:.3} Mbps", rate(p, 4 + 4 * level)?);
                }
                // What follows depends on the kind of switching (RFC 5307, section 1.3).
                match kind {
                    1..=4 if p.len >= 42 => {
                        say!(self, "{LINE}Min LSP Bandwidth: {:.3} Mbps", rate(p, 36)?);
                        say!(self, "{LINE}Interface MTU: {}", p.u16(40)?);
                    }
                    100 if p.len >= 41 => {
                        say!(self, "{LINE}Min LSP Bandwidth: {:.3} Mbps", rate(p, 36)?);
                        let sort = p.u8(40)?;
                        say!(self, "{LINE}Indication ");
                        self.named(&[(0, "Standard SONET/SDH"), (1, "Arbitrary SONET/SDH")], sort, "Unknown");
                        say!(self, " ({sort})");
                    }
                    _ => self.dump_under("\n\t\t    ", p.skip(36), p.len - 36),
                }
            }
            29 if p.len >= 6 => {
                say!(self, ", LM: {}, P: {}, P-ID: {}", p.u24(0)?, p.u8(3)?, p.u16(4)?);
            }
            31 | 32 if p.len >= 2 => {
                let flags = p.u8(0)?;
                say!(self, "{LINE}Flags: ");
                self.flags(
                    flags.into(),
                    &[
                        (0x80, "Address family IPv6"),
                        (0x40, "Backup"),
                        (0x20, "Value"),
                        (0x10, "Local significance"),
                        (0x08, "Set of adjacencies"),
                        (0x04, "Persistent"),
                    ],
                );
                say!(self, "{LINE}Weight: {}", p.u8(1)?);
                let mut rest = p.skip(2);
                if kind == 32 {
                    let id = rest.get(0, 6)?;
                    say!(self, "{LINE}Neighbor System-ID: ");
                    self.isis_id(id);
                    rest = rest.skip(6);
                }
                match (flags & 0x30, rest.len) {
                    (0x30, 3..) => say!(self, "{LINE}Label: {}", rest.u24(0)? & 0xf_ffff),
                    (0, 4..) => say!(self, "{LINE}Index: {}", rest.u32(0)?),
                    _ => return self.invalid(),
                }
            }
            3..=6 | 8..=12 | 18..=22 | 29 | 31 | 32 => {}
            _ => self.dump_under("\n\t\t    ", p, p.len),
        }
        Ok(())
    }

    fn isis_prefix(&mut self, address: [u8; 4], bits: u32) {
        let network = std::net::Ipv4Addr::from(address);
        say!(self, "IPv4 prefix: {:>15}/{bits}", network.to_string());
    }
    fn isis_way(&mut self, down: bool) {
        say!(self, ", Distribution: {}, Metric: ", if down { "down" } else { "up" });
    }

    /// A network with its metric (RFC 5305 for IPv4, RFC 5308 for IPv6), and what follows it.
    fn isis_network<'a>(&mut self, p: Part<'a>, six: bool) -> Done<Part<'a>> {
        self.o.s("\n\t      ");
        let head = if six { 6 } else { 5 };
        let label = if six { "IPv6 prefix: " } else { "IPv4 prefix: " };
        if p.len < head {
            self.o.s(label);
            self.invalid()?;
            return Ok(p.limit(0));
        }
        let control = p.u8(4)?;
        let (bits, most) = if six { (p.u8(5)?, 128) } else { (control & 0x3f, 32) };
        let size = usize::from(bits).div_ceil(8);
        if bits > most || head + size > p.len {
            say!(self, "{label}{bits} bits");
            self.invalid()?;
            return Ok(p.limit(0));
        }
        let mut address = [0; 16];
        address[..size].copy_from_slice(p.get(head, size)?);
        if six {
            self.o.s(label);
            self.ip6(address);
            say!(self, "/{bits}");
        } else {
            self.isis_prefix([address[0], address[1], address[2], address[3]], bits.into());
        }
        self.isis_way(control & 0x80 != 0);
        say!(self, "{}", p.u32(0)?);
        if six {
            self.o.s(if control & 0x40 != 0 { ", External" } else { ", Internal" });
        }
        let rest = p.skip(head + size);
        if control & if six { 0x20 } else { 0x40 } == 0 {
            return Ok(rest);
        }
        let size = if rest.len > 0 { usize::from(rest.u8(0)?) } else { 0 };
        say!(self, ", sub-TLVs present ({size})");
        if size >= rest.len {
            self.invalid()?;
            return Ok(p.limit(0));
        }
        self.isis_values(rest.slice(1, size), PREFIX, "\n\t        ", Self::isis_prefix_value)?;
        Ok(rest.skip(1 + size))
    }

    fn isis_prefix_value(&mut self, kind: u8, p: Part<'_>) -> Done {
        match kind {
            1 => {
                for at in (0..p.len.saturating_sub(3)).step_by(4) {
                    let tag = p.u32(at)?;
                    say!(self, ", 0x{tag:08x} (={tag})");
                }
            }
            2 => {
                for at in (0..p.len.saturating_sub(7)).step_by(8) {
                    say!(self, ", 0x{:016x}", p.u64(at)?);
                }
            }
            3 => {
                if p.len < 5 {
                    return self.invalid();
                }
                let (flags, way) = (p.u8(0)?, p.u8(1)?);
                self.o.s(", Flags ");
                self.isis_flags(
                    flags,
                    &[
                        (0x80, "Readvertisement"),
                        (0x40, "Node"),
                        (0x20, "No-PHP"),
                        (0x10, "Explicit NULL"),
                        (0x08, "Value"),
                        (0x04, "Local"),
                    ],
                );
                self.o.s(", Algo ");
                self.named(&[(0, "SPF"), (1, "strict-SPF")], way, "Unknown");
                say!(self, " ({way})");
                match p.len {
                    _ if flags & 8 != 0 => say!(self, ", label {}", p.u24(2)? & 0xf_ffff),
                    6.. => say!(self, ", index {}", p.u32(2)?),
                    _ => return self.invalid(),
                }
            }
            _ => self.dump_under("\n\t\t    ", p, p.len),
        }
        Ok(())
    }
    fn isis_flags(&mut self, value: u8, names: &[(u32, &str)]) {
        if names.iter().any(|(bit, _)| u32::from(value) & bit != 0) {
            self.flags(value.into(), names);
        } else {
            self.o.s("[None]");
        }
    }

    /// What a router can do (RFC 7981), of which segment routing is decoded (RFC 8667, section 3.1).
    fn isis_ability(&mut self, kind: u8, p: Part<'_>) -> Done {
        if kind != 2 {
            self.dump_under("\n\t\t", p, p.len);
            return Ok(());
        }
        if p.len < 4 {
            return self.invalid();
        }
        self.o.s(", Flags ");
        self.isis_flags(p.u8(0)?, &[(0x80, "ipv4"), (0x40, "ipv6")]);
        let mut rest = p.skip(1);
        while rest.len >= 3 {
            say!(self, ", Range {}", rest.u24(0)?);
            rest = rest.skip(3);
            if rest.len == 0 {
                break;
            }
            let size = if rest.len > 1 { usize::from(rest.u8(1)?) } else { 0 };
            match (rest.u8(0)?, size) {
                _ if size + 2 > rest.len => return self.invalid(),
                (1, 3) => say!(self, ", SID value {}", rest.u24(2)? & 0xf_ffff),
                (1, 4) => say!(self, ", SID value {}", rest.u32(2)?),
                _ => return self.invalid(),
            }
            rest = rest.skip(2 + size);
        }
        if rest.len > 0 {
            return self.invalid();
        }
        Ok(())
    }

    /// Bytes in groups of some, and a line for each sixteen.
    fn isis_groups(&mut self, bytes: &[u8], group: usize, line: &str) {
        for (i, byte) in bytes.iter().enumerate() {
            if i > 0 && i % 16 == 0 {
                self.o.s(line);
            }
            self.o.hex2(*byte);
            if i % group == group - 1 {
                self.o.c(b' ');
            }
        }
    }

    /// What a port tells of bridging (RFC 6329, section 13).
    fn isis_port(&mut self, kind: u8, p: Part<'_>) -> Done {
        match kind {
            4 if p.len >= 102 => {
                for (at, name) in [(0, "MCID"), (51, "AUX-MCID")] {
                    say!(self, "\n\t         {name}: ID: {}, Name: ", p.u8(at)?);
                    self.word(p.get(at + 1, 32)?);
                    say!(self, "\n\t              Lvl: {}, Digest: ", p.u16(at + 33)?);
                    self.isis_groups(p.get(at + 35, 16)?, 1, "");
                }
            }
            5 if p.len >= 33 => {
                let flags = p.u8(0)?;
                say!(self, "\n\t        RES: {} V: {}", flags >> 5, flags >> 4 & 1);
                say!(self, " A: {} D: {}\n\t         Digest: ", flags >> 2 & 3, flags & 3);
                self.isis_groups(p.get(1, 32)?, 4, "\n\t                 ");
            }
            6 => {
                let mut rest = p;
                while rest.len >= 6 {
                    let value = rest.u16(4)?;
                    say!(self, "\n\t           ECT: {:08x} BVID: {}", rest.u32(0)?, value >> 4);
                    say!(self, ", U:{} M:{} ", value >> 3 & 1, value >> 2 & 1);
                    rest = rest.skip(6);
                }
                if rest.len > 0 {
                    return self.invalid();
                }
            }
            4 | 5 => return self.invalid(),
            _ => {}
        }
        Ok(())
    }
    /// What a bridge tells of itself (RFC 6329, section 14 and section 16).
    fn isis_bridge(&mut self, kind: u8, p: Part<'_>) -> Done {
        const LINE: Line = "\n\t        ";
        match kind {
            1 => {
                if p.len < 19 {
                    return self.invalid();
                }
                say!(self, "{LINE}CIST Root-ID: {:08x} {:08x}", p.u32(0)?, p.u32(4)?);
                say!(self, ", Path Cost: {:08x}, Prio: {}", p.u32(8)?, p.u16(12)?);
                let value = p.u32(14)?;
                say!(self, "{LINE}RES: {}, V: {}", value >> 21, value >> 20 & 1);
                let trees = usize::from(p.u8(18)?);
                say!(self, ", SPSource-ID: {}, No of Trees: {trees}", value & 0xf_ffff);
                let mut rest = p.skip(19);
                for _ in 0..trees {
                    if rest.len < 8 {
                        return self.invalid();
                    }
                    let (flags, ids) = (rest.u8(0)?, rest.u24(5)?);
                    say!(self, "{LINE} U:{}, M:{}, A:{}", flags >> 7, flags >> 6 & 1, flags >> 5 & 1);
                    say!(self, ", RES:{}, ECT: {:08x}, BVID: {}, SPVID: {}", flags & 31, rest.u32(1)?, ids >> 12, ids & 0xfff);
                    rest = rest.skip(8);
                }
            }
            3 => {
                if p.len < 8 {
                    return self.invalid();
                }
                let vlan = p.u16(6)?;
                say!(self, "{LINE}BMAC: ");
                self.o.hexes(p.get(0, 6)?);
                say!(self, ", RES: {}, VID: {}", vlan >> 12, vlan & 0xfff);
                let mut rest = p.skip(8);
                while rest.len >= 4 {
                    let value = rest.u32(0)?;
                    say!(self, "{LINE}T: {}, R: {}", value >> 31, value >> 30 & 1);
                    say!(self, ", RES: {}, ISID: {}", value >> 24 & 63, value & 0xff_ffff);
                    rest = rest.skip(4);
                }
            }
            _ => {}
        }
        Ok(())
    }
}
