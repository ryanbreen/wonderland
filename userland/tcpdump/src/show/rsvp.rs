//! RSVP (RFC 2205), with the objects for traffic engineering (RFC 3209 and RFC 4090), refresh reduction (RFC 2961),
//! GMPLS (RFC 3471 and RFC 3473), classes of traffic (RFC 4124), and LSPs to many places (RFC 4875).
use super::{
    ospf::{rate, ENCODINGS, SWITCHING},
    *,
};

const MESSAGES: &[(u32, &str)] = &[
    (1, "Path"),
    (2, "Resv"),
    (3, "PathErr"),
    (4, "ResvErr"),
    (5, "PathTear"),
    (6, "ResvTear"),
    (7, "ResvConf"),
    (12, "Bundle"),
    (13, "Acknowledgement"),
    (14, "Hello (Old)"),
    (15, "Refresh"),
    (20, "Hello"),
];

type Names = &'static [(u32, &'static str)];
const FOUR: Names = &[(1, "IPv4"), (2, "IPv6")];
const ONE: Names = &[(1, "1")];
const LABEL: Names = &[
    (1, "Label"),
    (2, "Generalized Label"),
    (3, "Waveband Switching"),
];
const HOP: Names = &[
    (1, "IPv4"),
    (2, "IPv6"),
    (3, "IPv4 plus opt. TLVs"),
    (4, "IPv6 plus opt. TLVs"),
];
/// The objects: their number, their name, and the names of their kinds.
const OBJECTS: [(u8, &str, Names); 39] = [
    (
        1,
        "Session",
        &[
            (1, "IPv4"),
            (2, "IPv6"),
            (7, "Tunnel IPv4"),
            (11, "UNI IPv4"),
            (13, "IPv4 P2MP LSP Tunnel"),
            (14, "IPv6 P2MP LSP Tunnel"),
        ],
    ),
    (3, "RSVP Hop", HOP),
    (4, "Integrity", &[]),
    (5, "Time Values", ONE),
    (6, "Error Spec", HOP),
    (7, "Scope", &[]),
    (8, "Style", ONE),
    (9, "Flowspec", &[(1, "obsolete"), (2, "IntServ")]),
    (
        10,
        "FilterSpec",
        &[
            (1, "IPv4"),
            (2, "IPv6"),
            (3, "IPv6 Flow-label"),
            (7, "Tunnel IPv4"),
            (12, "IPv4 P2MP LSP Tunnel"),
            (13, "IPv6 P2MP LSP Tunnel"),
        ],
    ),
    (
        11,
        "Sender Template",
        &[
            (1, "IPv4"),
            (2, "IPv6"),
            (7, "Tunnel IPv4"),
            (12, "IPv4 P2MP LSP Tunnel"),
            (13, "IPv6 P2MP LSP Tunnel"),
        ],
    ),
    (12, "Sender TSpec", &[(2, "IntServ")]),
    (13, "Adspec", &[(2, "IntServ")]),
    (14, "Policy Data", &[]),
    (15, "Confirm", FOUR),
    (16, "Label", LABEL),
    (
        19,
        "Label Request",
        &[
            (1, "without label range"),
            (2, "with ATM label range"),
            (3, "with FR label range"),
            (4, "Generalized Label"),
        ],
    ),
    (20, "ERO", &[(1, "IPv4")]),
    (21, "RRO", &[(1, "IPv4")]),
    (22, "Hello", &[(1, "Hello Request"), (2, "Hello Ack")]),
    (23, "Message ID", ONE),
    (
        24,
        "Message ID Ack",
        &[(1, "Message id ack"), (2, "Message id nack")],
    ),
    (25, "Message ID List", ONE),
    (34, "Recovery Label", LABEL),
    (35, "Upstream Label", LABEL),
    (36, "Label Set", ONE),
    (37, "Protection", &[]),
    (
        50,
        "Sub-LSP to LSP",
        &[(1, "IPv4 sub-LSP"), (2, "IPv6 sub-LSP")],
    ),
    (63, "Detour", &[(7, "Tunnel IPv4")]),
    (66, "Class Type", ONE),
    (125, "Class Type (old)", ONE),
    (129, "Suggested Label", LABEL),
    (130, "Acceptable Label Set", &[]),
    (131, "Restart Capability", &[(1, "IPv4")]),
    (134, "Capability", ONE),
    (195, "Notify Request", FOUR),
    (196, "Administrative Status", ONE),
    (204, "Properties", ONE),
    (205, "Fast Re-Route", &[(1, "1"), (7, "Tunnel IPv4")]),
    (207, "Session Attribute", &[(7, "Tunnel IPv4")]),
];
const NETWORK: (u8, &str, Names) = (229, "Generalized UNI", ONE);
const CALLS: [(u8, &str, Names); 2] = [(230, "Call-ID", &[]), (236, "Call Capability", &[])];

const ERRORS: &[(u32, &str)] = &[
    (24, "Routing Problem"),
    (25, "Notify Error"),
    (28, "Diffserv TE Error"),
];
const ROUTING: &[(u32, &str)] = &[
    (1, "Bad EXPLICIT_ROUTE object"),
    (2, "Bad strict node"),
    (3, "Bad loose node"),
    (4, "Bad initial subobject"),
    (5, "No route available toward destination"),
    (6, "Unacceptable label value"),
    (7, "RRO indicated routing loops"),
    (8, "non-RSVP-capable router in the path"),
    (9, "MPLS label allocation failure"),
    (10, "Unsupported L3PID"),
];
const CLASSES: &[(u32, &str)] = &[
    (1, "Unexpected CT object"),
    (2, "Unsupported CT"),
    (3, "Invalid CT value"),
    (4, "CT/setup priority do not form a configured TE-Class"),
    (5, "CT/holding priority do not form a configured TE-Class"),
    (
        6,
        "CT/setup priority and CT/holding priority do not form a configured TE-Class",
    ),
    (7, "Inconsistency between signaled PSC and signaled CT"),
    (8, "Inconsistency between signaled PHBs and signaled CT"),
];
const STYLES: &[(u32, &str)] = &[
    (0x11, "Wildcard Filter"),
    (0x0a, "Fixed Filter"),
    (0x12, "Shared Explicit"),
];
const CARRIED: &[(u32, &str)] = &[
    (0x0800, "IPv4"),
    (0x0806, "ARP"),
    (0x8035, "Reverse ARP"),
    (0x809b, "Appletalk"),
    (0x86dd, "IPv6"),
    (0x8847, "MPLS unicast"),
];
/// What a generalized label carries (RFC 3471, section 3.1.1, and RFC 4328), from 1 on.
const PAYLOADS: [&str; 58] = [
    "Reserved",
    "Reserved",
    "Reserved",
    "Reserved",
    "Asynchronous mapping of E4",
    "Asynchronous mapping of DS3/T3",
    "Asynchronous mapping of E3",
    "Bit synchronous mapping of E3",
    "Byte synchronous mapping of E3",
    "Asynchronous mapping of DS2/T2",
    "Bit synchronous mapping of DS2/T2",
    "Reserved",
    "Asynchronous mapping of E1",
    "Byte synchronous mapping of E1",
    "Byte synchronous mapping of 31 * DS0",
    "Asynchronous mapping of DS1/T1",
    "Bit synchronous mapping of DS1/T1",
    "Byte synchronous mapping of DS1/T1",
    "VC-11 in VC-12",
    "Reserved",
    "Reserved",
    "DS1 SF Asynchronous",
    "DS1 ESF Asynchronous",
    "DS3 M23 Asynchronous",
    "DS3 C-Bit Parity Asynchronous",
    "VT/LOVC",
    "STS SPE/HOVC",
    "POS - No Scrambling, 16 bit CRC",
    "POS - No Scrambling, 32 bit CRC",
    "POS - Scrambling, 16 bit CRC",
    "POS - Scrambling, 32 bit CRC",
    "ATM mapping",
    "Ethernet PHY",
    "SONET/SDH",
    "Reserved (SONET deprecated)",
    "Digital Wrapper",
    "Lambda",
    "ANSI/ETSI PDH",
    "Reserved",
    "Link Access Protocol SDH (X.85 and X.86)",
    "FDDI",
    "DQDB (ETSI ETS 300 216)",
    "FiberChannel-3 (Services)",
    "HDLC",
    "Ethernet V2/DIX (only)",
    "Ethernet 802.3 (only)",
    "G.709 ODUj",
    "G.709 OTUk(v)",
    "CBR/CBRa",
    "CBRb",
    "BSOT",
    "BSNT",
    "IP/PPP (GFP)",
    "Ethernet MAC (framed GFP)",
    "Ethernet PHY (transparent GFP)",
    "ESCON",
    "FICON",
    "Fiber Channel",
];
const HOPS: &[(u32, &str)] = &[
    (0, "Reserved"),
    (1, "IPv4 prefix"),
    (2, "IPv6 prefix"),
    (3, "Label"),
    (32, "Autonomous system number"),
    (64, "MPLS label switched path termination"),
];
const PROTECTED: &[(u32, &str)] = &[
    (1, "Local protection available"),
    (2, "Local protection in use"),
    (4, "Bandwidth protection"),
    (8, "Node protection"),
];
const ATTRIBUTES: &[(u32, &str)] = &[
    (1, "Local Protection"),
    (2, "Label Recording"),
    (4, "SE Style"),
    (8, "Bandwidth protection"),
    (16, "Node protection"),
];
const STATUS: &[(u32, &str)] = &[
    (0x8000_0000, "Reflect"),
    (4, "Testing"),
    (2, "Admin-down"),
    (1, "Delete-in-progress"),
];
const RECOVERY: &[(u32, &str)] = &[
    (4, "RecoveryPath Transmit Enabled"),
    (2, "RecoveryPath Desired"),
    (1, "RecoveryPath Srefresh Capable"),
];
const SETS: &[(u32, &str)] = &[
    (0, "Inclusive list"),
    (1, "Exclusive list"),
    (2, "Inclusive range"),
    (3, "Exclusive range"),
];
const SERVICES: &[(u32, &str)] = &[
    (1, "Default/Global Information"),
    (2, "Guaranteed Service"),
    (5, "Controlled Load"),
];
const PARAMETERS: &[(u32, &str)] = &[
    (4, "IS hop cnt"),
    (6, "Path b/w estimate"),
    (8, "Minimum path latency"),
    (10, "Composed MTU"),
    (127, "Token Bucket TSpec"),
    (130, "Guaranteed Service RSpec"),
    (133, "End-to-end composed value for C"),
    (134, "End-to-end composed value for D"),
    (135, "Since-last-reshaping point composed C"),
    (136, "Since-last-reshaping point composed D"),
];
const USER: &[(u32, &str)] = &[
    (1, "Source TNA address"),
    (2, "Destination TNA address"),
    (3, "Diversity"),
    (4, "Egress label"),
    (5, "Service level"),
];
const FAMILIES: &[(u32, &str)] = &[
    (0, "Reserved"),
    (1, "IPv4"),
    (2, "IPv6"),
    (3, "NSAP"),
    (4, "HDLC"),
];

/// What became of an object.
enum Seen {
    Shown,
    /// One of its parts contradicts itself, which was said.
    Bad,
    Short,
    /// There is nothing to say, or nothing more: its bytes.
    Bytes,
}

impl Show {
    pub(super) fn rsvp(&mut self, p: Part<'_>) -> Done {
        self.proto = "rsvp";
        p.need(8)?;
        let (first, kind, size) = (p.u8(0)?, p.u8(1)?, p.size(6)?);
        let version = first >> 4;
        if version != 1 {
            say!(self, "ERROR: RSVP version {version} packet not supported");
            return Ok(());
        }
        if self.opt.verbose == 0 {
            say!(self, "RSVPv{version} ");
            self.named(MESSAGES, kind, "unknown (%)");
            say!(self, " Message, length: {}", p.len);
            return Ok(());
        }
        self.rsvp_message(p, "\n\t")?;
        if size < 8 {
            say!(self, "ERROR: common header too short {size} < 8");
            return Ok(());
        }
        // What is missing is told where it is missing.
        let whole = p.limit(size);
        let body = if size > p.len {
            Part { d: whole.d, len: size }.skip(8)
        } else {
            whole.skip(8)
        };
        if kind != 12 {
            return self.rsvp_objects(whole, body, "\n\t  ", "\n\t    ");
        }
        let mut rest = body;
        while rest.len > 0 {
            rest.need(8)?;
            let size = rest.size(6)?;
            if rest.u8(0)? >> 4 != 1 {
                say!(self, "ERROR: RSVP version {} packet not supported", rest.u8(0)? >> 4);
                return Ok(());
            }
            self.rsvp_message(rest, "\n\t  ")?;
            if size < 8 {
                say!(self, "ERROR: common header too short {size} < 8");
                return Ok(());
            }
            if size > rest.len {
                say!(self, "ERROR: common header too large {size} > {}", rest.len);
                return Ok(());
            }
            let whole = rest.limit(size);
            self.rsvp_objects(whole, whole.skip(8), "\n\t    ", "\n\t      ")?;
            rest = rest.skip(size);
        }
        Ok(())
    }

    fn rsvp_message(&mut self, p: Part<'_>, line: &str) -> Done {
        let (first, kind) = (p.u8(0)?, p.u8(1)?);
        say!(self, "{line}RSVPv{} ", first >> 4);
        self.named(MESSAGES, kind, "unknown, type: %");
        say!(self, " Message ({kind}), Flags: ");
        self.flags(u32::from(first & 15), &[(1, "Refresh reduction capable")]);
        say!(self, ", length: {}, ttl: {}, checksum: 0x{:04x}", p.u16(6)?, p.u8(4)?, p.u16(2)?);
        Ok(())
    }

    /// The objects `p` of a message `whole`.
    fn rsvp_objects(&mut self, whole: Part<'_>, mut p: Part<'_>, line: &str, inner: &str) -> Done {
        if name_of(MESSAGES, whole.u8(1)?.into()).is_none() {
            // Nothing says that these have objects.
            self.dump_under("\n\t    ", p, p.len);
            return p.need(p.len);
        }
        // The message, if all of it was captured.
        let end = 8 + p.len;
        let whole = if whole.d.len() == end { whole.d } else { &[] };
        while p.len >= 4 {
            p.need(4)?;
            let (size, number, kind) = (p.size(0)?, p.u8(2)?, p.u8(3)?);
            if size % 4 != 0 {
                say!(self, "{line}ERROR: object header size {size} not a multiple of 4");
                return Ok(());
            }
            if size < 4 {
                say!(self, "{line}ERROR: object header too short {size} < 4");
                return Ok(());
            }
            let object = OBJECTS
                .iter()
                .chain(&CALLS)
                .chain([&NETWORK])
                .find(|object| object.0 == number);
            let (name, kinds) = object.map_or(("Unknown", &[][..]), |object| (object.1, object.2));
            // What the first two bits ask of a node that does not know the object (RFC 2205, section 3.10).
            let unknown = match number >> 6 {
                0 | 1 => "reject",
                2 => "ignore silently",
                _ => "ignore and forward",
            };
            say!(self, "{line}{name} Object ({number}) Flags: [{unknown} if unknown], Class-Type: ");
            self.named(kinds, kind, "Unknown");
            say!(self, " ({kind}), length: {size}");
            if size > p.len {
                say!(self, "{line}ERROR: object goes past end of objects TLV");
                return Ok(());
            }
            let body = p.slice(4, size - 4);
            body.need(body.len)?;
            match self.rsvp_object(number, kind, body, inner, (whole, end - p.len + 4))? {
                Seen::Shown if self.opt.verbose > 1 => self.dump_under("\n\t    ", body, body.len),
                Seen::Shown | Seen::Bad => {}
                Seen::Short => say!(self, "{line}ERROR: object is too short"),
                Seen::Bytes => self.dump_under(inner, body, body.len),
            }
            p = p.skip(size);
        }
        Ok(())
    }

    /// The object `p`, which stands at a place of a message.
    fn rsvp_object(
        &mut self,
        number: u8,
        kind: u8,
        p: Part<'_>,
        line: &str,
        (whole, at): (&[u8], usize),
    ) -> Done<Seen> {
        // The bytes that each one has at least.
        let least = match (number, kind) {
            (1, 1) => 8,
            (1, 2) => 20,
            (1, 7 | 11 | 13) => 12,
            (1, 14) => 28,
            (1, 8) => 36,
            (3 | 6 | 10 | 11, 1) | (3 | 6, 3) | (10 | 11, 7) => 8,
            (3 | 6 | 10 | 11, 2) | (3 | 6, 4) | (10, 3) => 20,
            (4, 1) => 32,
            (5 | 8, 1) | (15 | 50 | 195, 1) => 4,
            (10, 8) => 20,
            (10 | 11, 12) => 16,
            (10 | 11, 13) => 40,
            (15 | 50 | 195, 2) => 16,
            (16 | 34 | 35 | 129, 3) => 12,
            (16 | 34 | 35 | 129, 1 | 2) => 4,
            (19, 1 | 4) => 4,
            (19, 2 | 3) => 12,
            (20 | 21, 1) => 0,
            (22, 1 | 2) => 8,
            (23..=25, 1 | 2) | (36, 1) => 4,
            (9 | 12 | 13, 2) => 4,
            (63, 7) => 8,
            (66 | 125 | 134 | 196 | 204, 1) | (229, 1) => 4,
            (131, 1) => 8,
            (205, 1) => 20,
            (205, 7) => 16,
            (207, 7) if p.len >= 4 => 4 + usize::from(p.u8(3)?),
            (207, 7) => 4,
            _ => return Ok(Seen::Bytes),
        };
        if p.len < least {
            return Ok(Seen::Short);
        }
        p.need(p.len)?;
        self.o.s(line);
        match (number, kind) {
            (1, 1 | 2) => {
                self.o.s(if kind == 1 { "IPv4 DestAddress: " } else { "IPv6 DestAddress: " });
                let at = self.rsvp_address(p, kind == 2)?;
                say!(self, ", Protocol ID: 0x{:02x}", p.u8(at)?);
                say!(self, "{line}Flags: [0x{:02x}], DestPort {}", p.u8(at + 1)?, p.u16(at + 2)?);
            }
            (1, 7 | 11 | 13) => {
                self.o.s(if kind == 13 { "IPv4 P2MP LSP ID: " } else { "IPv4 Tunnel EndPoint: " });
                self.ip4(p.array(0)?);
                say!(self, ", Tunnel ID: 0x{:04x}, Extended Tunnel ID: ", p.u16(6)?);
                self.ip4(p.array(8)?);
            }
            (1, 8) => {
                self.o.s("IPv6 Tunnel EndPoint: ");
                self.ip6(p.array(0)?);
                say!(self, ", Tunnel ID: 0x{:04x}, Extended Tunnel ID: ", p.u16(18)?);
                self.ip6(p.array(20)?);
            }
            (1, _) => {
                say!(self, "IPv6 P2MP LSP ID: 0x{:08x}", p.u32(0)?);
                say!(self, ", Tunnel ID: 0x{:04x}, Extended Tunnel ID: ", p.u16(6)?);
                self.ip6(p.array(8)?);
            }
            (3, _) => {
                self.o.s("Previous/Next Interface: ");
                let at = self.rsvp_address(p, kind % 2 == 0)?;
                say!(self, ", Logical Interface Handle: 0x{:08x}", p.u32(at)?);
                if p.len > 8 && self.opt.verbose < 2 {
                    return Ok(Seen::Bytes);
                }
            }
            (4, _) => {
                self.o.s("Key-ID 0x");
                self.rsvp_hex(p.get(2, 6)?);
                say!(self, ", Sequence 0x{:016x}, Flags ", p.u64(8)?);
                self.flags(p.u8(0)?.into(), &[(0x80, "Handshake")]);
                say!(self, "{line}MD5-sum 0x");
                let given = p.get(16, 16)?;
                self.rsvp_hex(given);
                // The checksum and the digest are 0 where it is made (RFC 2747, section 2).
                let proven = whole.get(at + 32..).and_then(|rest| {
                    let parts = [&whole[..2], &[0; 2], &whole[4..at + 16], &[0; 16], rest];
                    self.proven(given, &parts)
                });
                match proven {
                    None => self.o.s("  (unchecked)"),
                    Some(Ok(())) => self.o.s("  (valid)"),
                    Some(Err(right)) => {
                        self.o.c(b' ');
                        self.rsvp_hex(&right);
                        self.invalid()?;
                    }
                }
            }
            (5, _) => say!(self, "Refresh Period: {}ms", p.u32(0)?),
            (6, _) => {
                self.o.s("Error Node Address: ");
                let at = self.rsvp_address(p, kind % 2 == 0)?;
                let (code, value) = (u32::from(p.u8(at + 1)?), p.u16(at + 2)?.into());
                say!(self, ", Flags: [0x{:02x}]{line}Error Code: ", p.u8(at)?);
                self.named(ERRORS, code, "unknown");
                say!(self, " ({code})");
                let values = match code {
                    24 => ROUTING,
                    28 => CLASSES,
                    _ => &[],
                };
                match name_of(values, value) {
                    Some(name) => say!(self, ", Error Value: {name} ({value})"),
                    None if values.is_empty() => say!(self, ", Unknown Error Value ({value})"),
                    None => say!(self, ", Error Value: unknown ({value})"),
                }
            }
            (8, _) => {
                self.o.s("Reservation Style: ");
                self.named(STYLES, p.u24(1)?, "Unknown");
                say!(self, ", Flags: [0x{:02x}]", p.u8(0)?);
            }
            (9 | 12 | 13, _) => self.rsvp_service(p, line)?,
            (10 | 11, 12 | 13) => {
                self.o.s(if kind == 12 { "IPv4 Tunnel" } else { "IPv6 Tunnel" });
                self.o.s(" Sender Address: ");
                let at = self.rsvp_address(p, kind == 13)?;
                say!(self, ", LSP ID: 0x{:04x}{line}Sub-Group Originator ID: ", p.u16(at + 2)?);
                let end = self.rsvp_address(p.skip(at + 4), kind == 13)?;
                say!(self, ", Sub-Group ID: 0x{:04x}", p.u16(at + 4 + end + 2)?);
            }
            (10 | 11, _) => {
                let tunnel = matches!(kind, 7 | 8);
                if tunnel && number == 11 {
                    self.o.s("IPv4 Tunnel Sender Address: ");
                } else {
                    self.o.s("Source Address: ");
                }
                if kind == 8 {
                    self.ip4(p.array(0)?);
                    say!(self, ", LSP-ID: 0x{:04x}", p.u16(18)?);
                } else {
                    let at = self.rsvp_address(p, matches!(kind, 2 | 3))?;
                    match kind {
                        3 => say!(self, ", Flow Label: {}", p.u24(at + 1)?),
                        7 => say!(self, ", LSP-ID: 0x{:04x}", p.u16(at + 2)?),
                        _ => say!(self, ", Source Port: {}", p.u16(at + 2)?),
                    }
                }
            }
            (15 | 50 | 195, _) => {
                let six = kind == 2;
                match (number, six) {
                    (15, false) => self.o.s("IPv4 Receiver Address: "),
                    (15, true) => self.o.s("IPv6 Receiver Address: "),
                    (195, false) => self.o.s("IPv4 Notify Node Address: "),
                    (195, true) => self.o.s("IPv6 Notify Node Address: "),
                    _ => self.o.s("Sub-LSP destination address: "),
                }
                self.rsvp_address(p, six)?;
            }
            (16 | 34 | 35 | 129, 3) => {
                say!(self, "Waveband ID: {}{line}Start Label: {}", p.u32(0)?, p.u32(4)?);
                say!(self, ", Stop Label: {}", p.u32(8)?);
            }
            (16 | 34 | 35 | 129, _) => {
                let name = if kind == 1 { "Label: " } else { "Generalized Label: " };
                let most = if kind == 1 { p.len / 4 } else { 1 };
                for i in 0..most {
                    say!(self, "{}{name}{}", if i > 0 { line } else { "" }, p.u32(4 * i)?);
                }
            }
            (19, _) => self.rsvp_label_request(kind, p, line)?,
            (20 | 21, _) => return self.rsvp_route(p, line),
            (22, _) => {
                say!(self, "Source Instance: 0x{:08x}", p.u32(0)?);
                say!(self, ", Destination Instance: 0x{:08x}", p.u32(4)?);
            }
            (23..=25, _) => {
                say!(self, "Flags [0x{:02x}], epoch: {}", p.u8(0)?, p.u24(1)?);
                for at in (4..p.len / 4 * 4).step_by(4) {
                    let id = p.u32(at)?;
                    say!(self, "{line}  Message-ID 0x{id:08x} ({id})");
                }
            }
            (36, _) => {
                let action = p.u8(0)?;
                self.o.s("Action: ");
                self.named(SETS, action, "Unknown");
                say!(self, " ({action}), Label type: {}", p.u8(3)?);
                match action {
                    2 | 3 if p.len < 12 => return Ok(Seen::Short),
                    2 | 3 => say!(self, "{line}Start range: {}, End range: {}", p.u32(4)?, p.u32(8)?),
                    _ => {
                        for i in 1..p.len / 4 {
                            say!(self, "{line}Subchannel #{i}: {}", p.u32(4 * i)?);
                        }
                    }
                }
            }
            (63, _) => {
                for (i, at) in (0..p.len / 8 * 8).step_by(8).enumerate() {
                    say!(self, "{}PLR-ID: ", if i > 0 { line } else { "" });
                    self.ip4(p.array(at)?);
                    self.o.s(", Avoid-Node-ID: ");
                    self.ip4(p.array(at + 4)?);
                }
            }
            (66 | 125, _) => say!(self, "CT: {}", p.u32(0)? & 7),
            (131, _) => {
                say!(self, "Restart  Time: {}ms, Recovery Time: {}ms", p.u32(0)?, p.u32(4)?);
            }
            (134, _) => {
                let flags = p.u32(0)?;
                if flags & !7 != 0 {
                    say!(self, "[reserved=0x{:08x} must be zero]{line}", flags & !7);
                }
                self.o.s("Flags: ");
                self.flags(flags, RECOVERY);
            }
            (196, _) => {
                self.o.s("Flags ");
                self.flags(p.u32(0)?, STATUS);
            }
            (204, _) => {
                say!(self, "TLV count: {}, padding bytes: {}", p.u16(0)?, p.u16(2)?);
            }
            (205, _) => {
                say!(self, "Setup Priority: {}, Holding Priority: {}", p.u8(0)?, p.u8(1)?);
                say!(self, ", Hop-limit: {}, Bandwidth: {} Mbps", p.u8(2)?, general(rate(p, 4)?));
                let (any, but) = (p.u32(8)?, p.u32(12)?);
                if kind == 1 {
                    say!(self, "{line}Include-any: 0x{any:08x}, Exclude-any: 0x{but:08x}");
                    say!(self, ", Include-all: 0x{:08x}", p.u32(16)?);
                } else {
                    say!(self, "{line}Include Colors: 0x{any:08x}, Exclude Colors: 0x{but:08x}");
                }
            }
            (207, _) => {
                let size = usize::from(p.u8(3)?);
                self.o.s("Session Name: ");
                self.word(p.get(4, size)?);
                let flags = p.u8(2)?;
                say!(self, "{line}Setup Priority: {}, Holding Priority: {}", p.u8(0)?, p.u8(1)?);
                self.o.s(", Flags: ");
                self.flags(flags.into(), ATTRIBUTES);
                say!(self, " (0x{flags:x})");
            }
            _ => return self.rsvp_user(p, line),
        }
        Ok(Seen::Shown)
    }

    /// The bytes that the address at the start has.
    fn rsvp_address(&mut self, p: Part<'_>, six: bool) -> Done<usize> {
        if six {
            self.ip6(p.array(0)?);
            Ok(16)
        } else {
            self.ip4(p.array(0)?);
            Ok(4)
        }
    }
    fn rsvp_hex(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.o.hex2(byte);
        }
    }

    fn rsvp_label_request(&mut self, kind: u8, p: Part<'_>, line: &str) -> Done {
        if kind == 4 {
            let (encoding, switching, payload) = (p.u8(0)?, p.u8(1)?, p.u16(2)?);
            self.o.s("LSP Encoding Type: ");
            self.named(ENCODINGS, encoding, "Unknown");
            say!(self, " ({encoding}){line}Switching Type: ");
            self.named(SWITCHING, switching, "Unknown");
            say!(self, " ({switching}), Payload ID: ");
            let name = usize::from(payload).checked_sub(1).and_then(|i| PAYLOADS.get(i));
            self.o.s(name.unwrap_or(&"Unknown"));
            say!(self, " (0x{payload:04x})");
            return Ok(());
        }
        let most = if kind == 1 { p.len / 4 } else { 1 };
        for i in 0..most {
            let carried = p.u16(4 * i + 2)?;
            say!(self, "{}L3 Protocol ID: ", if i > 0 { line } else { "" });
            match name_of(CARRIED, carried.into()) {
                Some(name) => self.o.s(name),
                None => say!(self, "Unknown Protocol (0x{carried:04x})"),
            }
        }
        if kind == 2 {
            let (low, high) = (p.u16(4)?, p.u16(8)?);
            self.o.s(if low & 0x8000 != 0 { ", merge capability" } else { ", no merge capability" });
            say!(self, "{line}Minimum VPI/VCI: {}/{}", low & 0xfff, p.u16(6)? & 0xfff);
            say!(self, "{line}Maximum VPI/VCI: {}/{}", high & 0xfff, p.u16(10)? & 0xfff);
        }
        if kind == 3 {
            let (low, high) = (p.u32(4)?, p.u32(8)?);
            let bits = match low >> 23 & 3 {
                0 => "10 bit DLCI",
                2 => "23 bit DLCI",
                _ => "unknown DLCI length",
            };
            say!(self, "{line}Minimum/Maximum DLCI: {}/{}", low & 0x7f_ffff, high & 0x7f_ffff);
            say!(self, ", {bits}");
        }
        Ok(())
    }

    /// The route that is asked for, or that was taken (RFC 3209, sections 4.3 and 4.4).
    fn rsvp_route(&mut self, mut p: Part<'_>, line: &str) -> Done<Seen> {
        let mut first = true;
        while p.len > 0 {
            if !first {
                self.o.s(line);
            }
            first = false;
            if p.len < 2 {
                self.invalid()?;
                return Ok(Seen::Bad);
            }
            let (kind, size) = (p.u8(0)?, usize::from(p.u8(1)?));
            let (loose, kind) = (kind & 0x80 != 0, kind & 0x7f);
            self.o.s("Subobject Type: ");
            self.named(HOPS, kind, "Unknown %");
            say!(self, ", length {size}");
            if size < 2 || size > p.len {
                self.invalid()?;
                return Ok(Seen::Bad);
            }
            let whole = match kind {
                1 | 3 => 8,
                2 => 20,
                _ => size,
            };
            if size != whole {
                say!(self, " ERROR: length != {whole}");
                self.invalid()?;
                return Ok(Seen::Bad);
            }
            match kind {
                1 | 2 => {
                    let six = kind == 2;
                    let at = if six { 18 } else { 6 };
                    let bits = p.u8(at)?;
                    let most = if six { 128 } else { 32 };
                    if bits > most {
                        say!(self, " ERROR: Prefix length {bits} > {most}");
                        self.invalid()?;
                return Ok(Seen::Bad);
                    }
                    self.o.s(if loose { ", Loose, " } else { ", Strict, " });
                    self.rsvp_address(p.skip(2), six)?;
                    say!(self, "/{bits}, Flags: ");
                    self.flags(p.u8(at + 1)?.into(), PROTECTED);
                }
                3 => {
                    let (flags, kind) = (p.u8(2)?, p.u8(3)?);
                    self.o.s(", Flags: ");
                    self.flags(flags.into(), &[(1, "Global")]);
                    say!(self, " (0x{flags:x}), Class-Type: ");
                    self.named(LABEL, kind, "Unknown");
                    say!(self, " ({kind}), {}", p.u32(4)?);
                }
                32 if size >= 4 => say!(self, ", AS {}", p.u16(2)?),
                _ => {}
            }
            p = p.skip(size);
        }
        Ok(Seen::Shown)
    }

    /// What a flow asks for, or a path offers (RFC 2210, section 3).
    fn rsvp_service(&mut self, p: Part<'_>, line: &str) -> Done {
        say!(self, "Msg-Version: {}, length: {}", p.u8(0)? >> 4, u32::from(p.u16(2)?) * 4);
        let mut rest = p.skip(4);
        while rest.len >= 4 {
            let (service, size) = (rest.u8(0)?, rest.size(2)? * 4);
            let broken = if rest.u8(1)? & 0x80 != 0 { "" } else { "not " };
            say!(self, "{line}Service Type: ");
            self.named(SERVICES, service, "unknown");
            say!(self, " ({service}), break bit {broken}set, Service length: {size}");
            let mut values = rest.slice(4, size);
            while values.len >= 4 {
                let (kind, size) = (values.u8(0)?, values.size(2)? * 4);
                say!(self, "\n\t      Parameter ID: ");
                self.named(PARAMETERS, kind, "unknown");
                say!(self, " ({kind}), length: {size}, Flags: [0x{:02x}]", values.u8(1)?);
                if size + 4 > values.len {
                    return self.invalid();
                }
                self.rsvp_value(kind, values.slice(4, size))?;
                values = values.skip(4 + size);
            }
            if 4 + size > rest.len {
                return self.invalid();
            }
            rest = rest.skip(4 + size);
        }
        Ok(())
    }

    fn rsvp_value(&mut self, kind: u8, p: Part<'_>) -> Done {
        match (kind, p.len) {
            (4, 4) => say!(self, "\n\t\tIS hop count: {}", p.u32(0)?),
            (6, 4) => say!(self, "\n\t\tPath b/w estimate: {} Mbps", general(rate(p, 0)?)),
            (8, 4) => {
                self.o.s("\n\t\tMinimum path latency: ");
                match p.u32(0)? {
                    u32::MAX => self.o.s("don't care"),
                    latency => say!(self, "{latency}"),
                }
            }
            (10, 4) => say!(self, "\n\t\tComposed MTU: {} bytes", p.u32(0)?),
            (127, 20) => {
                say!(self, "\n\t\tToken Bucket Rate: {} Mbps", general(rate(p, 0)?));
                let bucket = f32::from_be_bytes(p.array(4)?);
                say!(self, "\n\t\tToken Bucket Size: {} bytes", general(bucket.into()));
                say!(self, "\n\t\tPeak Data Rate: {} Mbps", general(rate(p, 8)?));
                say!(self, "\n\t\tMinimum Policed Unit: {} bytes", p.u32(12)?);
                say!(self, "\n\t\tMaximum Packet Size: {} bytes", p.u32(16)?);
            }
            (130, 8) => {
                say!(self, "\n\t\tRate: {} Mbps", general(rate(p, 0)?));
                say!(self, "\n\t\tSlack Term: {}", p.u32(4)?);
            }
            (133..=136, 4) => say!(self, "\n\t\tValue: {}", p.u32(0)?),
            (4 | 6 | 8 | 10 | 127 | 130 | 133..=136, _) => {}
            // With -vv the whole object follows.
            _ if self.opt.verbose > 1 => {}
            _ => self.dump_under("\n\t\t", p, p.len),
        }
        Ok(())
    }

    /// The parts of what a user asks of an optical network.
    fn rsvp_user(&mut self, mut p: Part<'_>, line: &str) -> Done<Seen> {
        let mut first = true;
        while p.len > 0 {
            if !first {
                self.o.s(line);
            }
            first = false;
            if p.len < 4 {
                self.invalid()?;
                return Ok(Seen::Bad);
            }
            let (size, kind, family) = (p.size(0)?, p.u8(2)?, p.u8(3)?);
            self.o.s("Subobject Type: ");
            self.named(USER, kind, "Unknown");
            say!(self, " ({kind}), AF: ");
            self.named(FAMILIES, family, "Unknown");
            say!(self, " ({family}), length: {size}");
            if size < 4 || size > p.len {
                self.invalid()?;
                return Ok(Seen::Bad);
            }
            let part = p.limit(size);
            match (kind, family) {
                (1 | 2, 1) if size >= 8 => {
                    say!(self, "{line}  UNI IPv4 TNA address: ");
                    self.ip4(part.array(4)?);
                }
                (1 | 2, 2) if size >= 20 => {
                    say!(self, "{line}  UNI IPv6 TNA address: ");
                    self.ip6(part.array(4)?);
                }
                (1 | 2, 0..=2 | 4) => {}
                (4, _) if size >= 16 => {
                    say!(self, "{line}  U-bit: {}, Label type: {}", part.u8(4)? >> 7, part.u8(7)?);
                    say!(self, ", Logical port id: {}, Label: {}", part.u32(8)?, part.u32(12)?);
                }
                (5, _) if size >= 5 => say!(self, "{line}  Service level: {}", part.u8(4)?),
                (4 | 5, _) => {}
                _ if self.opt.verbose > 1 => {}
                _ => self.dump_under(line, part, size),
            }
            p = p.skip(size);
        }
        Ok(Seen::Shown)
    }
}

/// A number with ten digits at most, and with a power of ten where it is very small or large.
fn general(value: f64) -> String {
    let text = format!("{value:.9e}");
    let Some((digits, power)) = text.split_once('e') else {
        // Infinite, or no number.
        return text.to_lowercase();
    };
    let power: i32 = power.parse().unwrap_or(0);
    let trim = |text: &str| {
        if text.contains('.') {
            text.trim_end_matches('0').trim_end_matches('.').to_owned()
        } else {
            text.to_owned()
        }
    };
    if (-4..10).contains(&power) {
        return trim(&format!("{value:.*}", (9 - power) as usize));
    }
    let sign = if power < 0 { '-' } else { '+' };
    format!("{}e{sign}{:02}", trim(digits), power.abs())
}
