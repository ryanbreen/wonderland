//! LDP, by which routers tell each other their labels (RFC 5036), with its restart (RFC 3478),
//! and the pseudowires that it sets up (RFC 4447, with IANA's numbers from RFC 4446 and the
//! checks of RFC 5085).
use super::*;

const MESSAGES: &[(u32, &str)] = &[
    (0x0001, "Notification"),
    (0x0100, "Hello"),
    (0x0200, "Initialization"),
    (0x0201, "Keepalive"),
    (0x0300, "Address"),
    (0x0301, "Address Withdraw"),
    (0x0400, "Label Mapping"),
    (0x0401, "Label Request"),
    (0x0402, "Label Withdraw"),
    (0x0403, "Label Release"),
    (0x0404, "Label Abort Request"),
];
/// The parameters, and how many bytes one has at least.
const PARAMETERS: &[(u16, &str, usize)] = &[
    (0x0100, "FEC", 1),
    (0x0101, "Address List", 2),
    (0x0103, "Hop Count", 0),
    (0x0104, "Path Vector", 0),
    (0x0200, "Generic Label", 4),
    (0x0201, "ATM Label", 0),
    (0x0202, "Frame-Relay Label", 0),
    (0x0300, "Status", 8),
    (0x0301, "Extended Status", 0),
    (0x0302, "Returned PDU", 0),
    (0x0303, "Returned Message", 0),
    (0x0400, "Common Hello Parameters", 4),
    (0x0401, "IPv4 Transport Address", 4),
    (0x0402, "Configuration Sequence Number", 4),
    (0x0403, "IPv6 Transport Address", 16),
    (0x0500, "Common Session Parameters", 14),
    (0x0501, "ATM Session Parameters", 0),
    (0x0502, "Frame-Relay Session Parameters", 0),
    (0x0503, "Fault-Tolerant Session Parameters", 12),
    (0x0600, "Label Request Message ID", 0),
    (0x0601, "MTU", 2),
];
const FAMILIES: &[(u32, &str)] = &[(1, "IPv4"), (2, "IPv6"), (3, "NSAP")];
/// What a wire carries, by its number less one.
const WIRES: [&str; 25] = [
    "Frame Relay DLCI (Martini Mode)",
    "ATM AAL5 SDU VCC transport",
    "ATM transparent cell transport",
    "Ethernet VLAN",
    "Ethernet",
    "Cisco-HDLC",
    "PPP",
    "SONET/SDH Circuit Emulation Service over MPLS",
    "ATM n-to-one VCC cell transport",
    "ATM n-to-one VPC cell transport",
    "IP Layer2 Transport",
    "ATM one-to-one VCC Cell Mode",
    "ATM one-to-one VPC Cell Mode",
    "ATM AAL5 PDU VCC transport",
    "Frame-Relay Port mode",
    "SONET/SDH Circuit Emulation over Packet",
    "Structure-agnostic E1 over Packet",
    "Structure-agnostic T1 (DS1) over Packet",
    "Structure-agnostic E3 over Packet",
    "Structure-agnostic T3 (DS3) over Packet",
    "CESoPSN basic mode",
    "TDMoIP basic mode",
    "CESoPSN TDM with CAS",
    "TDMoIP TDM with CAS",
    "Frame Relay DLCI",
];
const INTERFACE: &[(u32, &str)] = &[(1, "MTU"), (3, "Description"), (0x0c, "VCCV")];
const CHANNELS: &[(u32, &str)] = &[
    (1, "PWE3 control word"),
    (2, "MPLS Router Alert Label"),
    (4, "MPLS inner label TTL = 1"),
];
const CHECKS: &[(u32, &str)] = &[(1, "ICMP Ping"), (2, "LSP Ping"), (4, "BFD")];

impl Show {
    /// Whole units one after another. What begins in the middle of one shows the version that
    /// it seems to have.
    pub(super) fn ldp(&mut self, p: Part<'_>) -> Done {
        self.proto = "ldp";
        let mut rest = p;
        let mut first = true;
        while rest.len >= 10 {
            let (version, size) = (rest.u16(0)?, rest.size(2)?);
            match (self.opt.verbose > 0, first) {
                (true, _) => self.o.s("\n\t"),
                (false, false) => self.o.s(", "),
                (false, true) => {}
            }
            first = false;
            if version != 1 {
                say!(self, "LDP version {version} packet not supported");
                return Ok(());
            }
            if size < 6 {
                say!(self, "LDP, pdu-length: {size} (too short, < 6)");
                return Ok(());
            }
            self.o.s("LDP, Label-Space-ID: ");
            self.o.ip4(rest.array(4)?);
            say!(self, ":{}, pdu-length: {size}", rest.u16(8)?);
            if self.opt.verbose > 0 {
                self.ldp_messages(rest.skip(4).limit(size).skip(6))?;
            }
            if size + 4 > rest.len {
                return Err(Cut);
            }
            rest = rest.skip(4 + size);
        }
        Ok(())
    }
    fn ldp_messages(&mut self, mut rest: Part<'_>) -> Done {
        while rest.len >= 8 {
            let (head, size) = (rest.u16(0)?, rest.size(2)?);
            self.o.s("\n\t  ");
            self.named(MESSAGES, head & 0x7fff, "Unknown");
            say!(
                self,
                " Message (0x{:04x}), length: {size}, Message ID: 0x{:08x}, Flags: [{} if unknown]",
                head & 0x7fff,
                rest.u32(4)?,
                ["ignore", "continue processing"][usize::from(head >> 15)]
            );
            if size < 4 {
                return self.invalid();
            }
            if size + 4 > rest.len {
                return Err(Cut);
            }
            let parts = rest.limit(4 + size).skip(8);
            let known = name_of(MESSAGES, (head & 0x7fff).into()).is_some();
            if known {
                self.ldp_parameters(parts)?;
            }
            if !known || self.opt.verbose > 1 {
                self.dump_under("\n\t  ", parts, parts.len);
            }
            rest = rest.skip(4 + size);
        }
        Ok(())
    }
    fn ldp_parameters(&mut self, mut rest: Part<'_>) -> Done {
        while rest.len >= 4 {
            let (head, size) = (rest.u16(0)?, rest.size(2)?);
            if size + 4 > rest.len {
                self.o.s("\n\t\t TLV contents go past end of message");
                return Ok(());
            }
            let kind = head & 0x3fff;
            let known = PARAMETERS.iter().find(|k| k.0 == kind);
            let (name, least) = known.map_or(("Unknown", 0), |k| (k.1, k.2));
            say!(
                self,
                "\n\t    {name} TLV (0x{kind:04x}), length: {size}, Flags: [{} and {} forward if unknown]",
                ["ignore", "continue processing"][usize::from(head >> 15)],
                ["don't", "do"][usize::from(head >> 14 & 1)]
            );
            let p = rest.skip(4).limit(size);
            if size < least {
                say!(self, " [tlv length {size} < {least}] (invalid)");
            } else {
                self.o.s("\n\t      ");
                self.ldp_parameter(kind, p)?;
            }
            rest = rest.skip(4 + size);
        }
        Ok(())
    }
    fn ldp_parameter(&mut self, kind: u16, p: Part<'_>) -> Done {
        match kind {
            0x0100 => self.ldp_classes(p)?,
            0x0101 => {
                let family = p.u16(0)?;
                self.o.s("Address Family: ");
                self.named(FAMILIES, family, "Unknown (%)");
                self.o.s(", addresses");
                let mut rest = p.skip(2);
                while family == 1 && rest.len >= 4 {
                    self.o.c(b' ');
                    self.o.ip4(rest.array(0)?);
                    rest = rest.skip(4);
                }
                while family == 2 && rest.len >= 16 {
                    self.o.c(b' ');
                    self.o.ip6(&rest.array(0)?);
                    rest = rest.skip(16);
                }
            }
            0x0200 => say!(self, "Label: {}", p.u32(0)? & 0xf_ffff),
            0x0300 => {
                let status = p.u32(0)?;
                say!(
                    self,
                    "Status: 0x{:02x}, Flags: [{} and {} forward]",
                    status & 0x3fff_ffff,
                    ["Advisory Notification", "Fatal error"][(status >> 31) as usize],
                    ["don't", "do"][(status >> 30 & 1) as usize]
                );
                if p.u32(4)? != 0 {
                    say!(self, ", causing Message ID: 0x{:08x}", p.u32(4)?);
                }
            }
            0x0400 => {
                let flags = p.u16(2)?;
                say!(
                    self,
                    "Hold Time: {}s, Flags: [{} Hello{}]",
                    p.u16(0)?,
                    ["Link", "Targeted"][usize::from(flags >> 15)],
                    ["", ", Request for targeted Hellos"][usize::from(flags >> 14 & 1)]
                );
            }
            0x0401 => {
                self.o.s("IPv4 Transport Address: ");
                self.o.ip4(p.array(0)?);
            }
            0x0402 => say!(self, "Sequence Number: {}", p.u32(0)?),
            0x0403 => {
                self.o.s("IPv6 Transport Address: ");
                self.o.ip6(&p.array(0)?);
            }
            0x0500 => {
                let flags = p.u8(4)?;
                say!(
                    self,
                    "Version: {}, Keepalive: {}s, Flags: [Downstream {}, Loop Detection {}]",
                    p.u16(0)?,
                    p.u16(2)?,
                    ["Unsolicited", "On Demand"][usize::from(flags >> 7)],
                    ["Disabled", "Enabled"][usize::from(flags >> 6 & 1)]
                );
                say!(
                    self,
                    "\n\t      Path Vector Limit {}, Max-PDU length: {}, Receiver Label-Space-ID ",
                    p.u8(5)?,
                    p.u16(6)?
                );
                self.o.ip4(p.array(8)?);
                say!(self, ":{}", p.u16(12)?);
            }
            0x0503 => {
                let flags = p.u16(0)?;
                let pick = |bit: u16, not, set| if flags & bit != 0 { set } else { not };
                say!(
                    self,
                    "Flags: [{}, {}, {}, {}, {}], Reconnect Timeout: {}ms, Recovery Time: {}ms",
                    pick(0x8000, "No Reconnect", "Reconnect"),
                    pick(8, "Don't Save State", "Save State"),
                    pick(4, "No All-Label Protection", "All-Label Protection"),
                    pick(2, "All Labels Checkpoint", "Sequence Numbered Label Checkpoint"),
                    pick(1, "Don't Re-Learn State", "Re-Learn State"),
                    p.u32(4)?,
                    p.u32(8)?
                );
            }
            0x0601 => say!(self, "MTU: {}", p.u16(0)?),
            _ => {
                self.o.0.truncate(self.o.0.len() - "\n\t      ".len());
                // With `-vv` the message's own bytes follow.
                if self.opt.verbose < 2 {
                    self.dump_under("\n\t      ", p, p.len);
                }
            }
        }
        // What the capture left out cuts the packet off here.
        p.need(p.len)
    }
    /// The classes of packets that a label stands for.
    fn ldp_classes(&mut self, p: Part<'_>) -> Done {
        let mut rest = p;
        while rest.len > 0 {
            if rest.len < p.len {
                self.o.s("\n\t      ");
            }
            let kind = rest.u8(0)?;
            let name = match kind {
                1 => "Wildcard",
                2 => "Prefix",
                3 => "Host address",
                0x80 => "Martini VC",
                _ => "Unknown",
            };
            say!(self, "{name} FEC (0x{kind:02x})");
            let after = rest.skip(1);
            rest = match kind {
                1 => after,
                2 => {
                    if after.len < 2 {
                        say!(self, " [tlv length {} < 2] (invalid)", after.len);
                        return Ok(());
                    }
                    let (family, body) = (after.u16(0)?, after.skip(2));
                    let six = match family {
                        1 => false,
                        2 => true,
                        _ => {
                            say!(self, ": Address family {family} prefix");
                            return Ok(());
                        }
                    };
                    say!(self, ": IPv{} prefix ", if six { 6 } else { 4 });
                    if body.len == 0 {
                        return self.invalid();
                    }
                    let bits = body.u8(0)?;
                    let size = usize::from(bits).div_ceil(8);
                    if bits > if six { 128 } else { 32 } || size + 1 > body.len {
                        self.o.s("(invalid length)");
                        return Ok(());
                    }
                    let mut whole = [0; 16];
                    whole[..size].copy_from_slice(body.get(1, size)?);
                    if six {
                        self.o.ip6(&whole);
                    } else {
                        self.o.ip4([whole[0], whole[1], whole[2], whole[3]]);
                    }
                    say!(self, "/{bits}");
                    body.skip(1 + size)
                }
                0x80 => match self.ldp_wire(after)? {
                    Some(rest) => rest,
                    None => return Ok(()),
                },
                _ => return Ok(()),
            };
        }
        Ok(())
    }
    fn ldp_wire<'a>(&mut self, p: Part<'a>) -> Done<Option<Part<'a>>> {
        if p.len < 7 {
            say!(self, " [tlv length {} < 7] (invalid)", p.len);
            return Ok(None);
        }
        let (head, size) = (p.u16(0)?, usize::from(p.u8(2)?));
        let kind = usize::from(head & 0x7fff);
        say!(
            self,
            ": {}, {}control word, group-ID {}",
            kind.checked_sub(1).and_then(|k| WIRES.get(k)).unwrap_or(&"Unknown"),
            if head & 0x8000 == 0 { "no " } else { "" },
            p.u32(3)?
        );
        let body = p.skip(7);
        if size > body.len || (1..4).contains(&size) {
            say!(self, ", VC-info-length: {size} (invalid)");
            return Ok(None);
        }
        let mut rest = body.limit(size);
        if size > 0 {
            say!(self, ", VC-ID {}", rest.u32(0)?);
            rest = rest.skip(4);
        }
        say!(self, ", VC-info-length: {size}");
        while rest.len >= 2 {
            let (kind, size) = (rest.u8(0)?, usize::from(rest.u8(1)?));
            if size < 2 || size > rest.len {
                break;
            }
            self.o.s("\n\t\tInterface Parameter: ");
            self.named(INTERFACE, kind, "Unknown");
            say!(self, " (0x{kind:02x}), len {size}");
            let value = rest.skip(2).limit(size - 2);
            match kind {
                1 if value.len >= 2 => say!(self, ": {}", value.u16(0)?),
                3 => {
                    self.o.s(": ");
                    self.o.text(value.get(0, value.len)?);
                }
                0x0c if value.len >= 2 => {
                    let (channels, checks) = (value.u8(0)?, value.u8(1)?);
                    say!(self, "\n\t\t  Control Channels (0x{channels:02x}) = ");
                    self.flags(channels.into(), CHANNELS);
                    say!(self, "\n\t\t  CV Types (0x{checks:02x}) = ");
                    self.flags(checks.into(), CHECKS);
                }
                1 | 0x0c => self.invalid()?,
                _ => {
                    value.need(value.len)?;
                    self.dump_under("\n\t\t  ", value, value.len);
                }
            }
            rest = rest.skip(size);
        }
        Ok(Some(body.skip(size)))
    }
}
