//! EIGRP (RFC 7868), and the parts that it has for AppleTalk.
use super::*;

const KINDS: &[(u32, &str)] = &[
    (1, "Update"),
    (3, "Query"),
    (4, "Reply"),
    (5, "Hello"),
    (6, "IPX SAP"),
    (7, "Probe"),
];
const FLAGS: &[(u32, &str)] = &[
    (1, "Init"),
    (2, "Conditionally Received"),
    (4, "Restart"),
    (8, "End-of-Table"),
];
/// The parts: number, name, and the bytes that each has at least with its number and length.
const PARTS: [(u16, &str, usize); 12] = [
    (0x0001, "General Parameters", 12),
    (0x0002, "Authentication", 0),
    (0x0003, "Sequence", 0),
    (0x0004, "Software Version", 8),
    (0x0005, "Next Multicast Sequence", 0),
    (0x0102, "IP Internal routes", 26),
    (0x0103, "IP External routes", 46),
    (0x0202, "AppleTalk Internal routes", 28),
    (0x0203, "AppleTalk External routes", 44),
    (0x0204, "AppleTalk Cable setup", 12),
    (0x0302, "IPX Internal routes", 0),
    (0x0303, "IPX External routes", 0),
];
/// Where a route is from (section 6.9.1.3).
const ORIGINS: &[(u32, &str)] = &[
    (1, "IGRP"),
    (2, "EIGRP"),
    (3, "Static"),
    (4, "RIP"),
    (5, "Hello"),
    (6, "OSPF"),
    (7, "IS-IS"),
    (8, "EGP"),
    (9, "BGP"),
    (10, "IDRP"),
    (11, "Connected"),
];

impl Show {
    pub(super) fn eigrp(&mut self, p: Part<'_>) -> Done {
        self.proto = "eigrp";
        let version = p.u8(0)?;
        if version != 2 {
            say!(self, "EIGRP version {version} packet not supported");
            return Ok(());
        }
        p.need(20)?;
        let kind = u32::from(p.u8(1)?);
        if self.opt.verbose == 0 {
            self.o.s("EIGRP ");
            self.named(KINDS, kind, "unknown (%)");
            say!(self, ", length: {}", p.len);
            return Ok(());
        }
        let size = p.len - 20;
        say!(self, "\n\tEIGRP v{version}, opcode: ");
        self.named(KINDS, kind, "unknown, type: %");
        say!(self, " ({kind}), chksum: 0x{:04x}, Flags: ", p.u16(2)?);
        self.flags(p.u32(4)?, FLAGS);
        say!(self, "\n\tseq: 0x{:08x}, ack: 0x{:08x}", p.u32(8)?, p.u32(12)?);
        say!(self, ", VRID: {}, AS: {}, length: {size}", p.u16(16)?, p.u16(18)?);
        let mut rest = p.skip(20);
        while rest.len > 0 {
            if rest.len < 4 {
                return Err(Cut);
            }
            let (kind, size) = (rest.u16(0)?, rest.size(2)?);
            if size < 4 || size > rest.len {
                self.dump_under("\n\t    ", rest.skip(4), rest.len);
                return Ok(());
            }
            let (name, least) = match PARTS.iter().find(|part| part.0 == kind) {
                Some(&(_, name, least)) => (name, least),
                None => ("Unknown", 0),
            };
            say!(self, "\n\t  {name} TLV (0x{kind:04x}), length: {size}");
            let part = rest.slice(4, size - 4);
            if size < least {
                say!(self, " (too short, < {least})");
            } else {
                self.eigrp_part(kind, part)?;
            }
            // What has no least length here has no decoder either.
            if self.opt.verbose > 1 || least == 0 {
                self.dump_under("\n\t    ", part, part.len);
            }
            part.need(part.len)?;
            rest = rest.skip(size);
        }
        Ok(())
    }

    fn eigrp_part(&mut self, kind: u16, p: Part<'_>) -> Done {
        match kind {
            1 => {
                p.need(8)?;
                say!(self, "\n\t    holdtime: {}s", p.u16(6)?);
                for (i, factor) in p.get(0, 5)?.iter().enumerate() {
                    say!(self, ", k{} {factor}", i + 1);
                }
            }
            4 => {
                let [a, b, c, d] = p.array(0)?;
                say!(self, "\n\t    IOS version: {a}.{b}, EIGRP version {c}.{d}");
            }
            0x102 | 0x103 => {
                // The next hop, for a route from elsewhere its origin, the metric, and the prefix.
                let metric = if kind == 0x102 { 4 } else { 24 };
                let hop: [u8; 4] = p.array(0)?;
                let bits = p.u8(metric + 16)?;
                if bits > 32 {
                    say!(self, "\n\t    illegal prefix length {bits}");
                    return Ok(());
                }
                let mut prefix = [0; 4];
                let size = usize::from(bits).div_ceil(8);
                if metric + 17 + size > p.len {
                    return Err(Cut);
                }
                prefix[..size].copy_from_slice(p.get(metric + 17, size)?);
                let prefix = std::net::Ipv4Addr::from(prefix).to_string();
                say!(self, "\n\t    IPv4 prefix: {prefix:>15}/{bits}, nexthop: ");
                if hop == [0; 4] {
                    self.o.s("self");
                } else {
                    self.ip4(hop);
                }
                if kind == 0x103 {
                    let router = p.array(4)?;
                    self.o.s("\n\t      origin-router ");
                    self.ip4(router);
                    self.eigrp_origin(p, p.u8(22)?, p.u8(23)?, 12)?;
                    say!(self, ", metric {}", p.u32(16)?);
                }
                self.eigrp_metric(p.skip(metric))?;
            }
            0x202 | 0x203 => {
                let metric = if kind == 0x202 { 4 } else { 20 };
                p.need(metric + 20)?;
                let (first, last) = (p.u16(metric + 16)?, p.u16(metric + 18)?);
                say!(self, "\n\t     Cable-Range: {first}-{last}, nexthop: {}.{}", p.u16(0)?, p.u16(2)?);
                if kind == 0x203 {
                    say!(self, "\n\t      origin-router {}", p.u32(4)?);
                    self.eigrp_origin(p, p.u8(16)?, p.u8(17)?, 12)?;
                    say!(self, ", metric {}", p.u16(18)?);
                }
                self.eigrp_metric(p.skip(metric))?;
            }
            0x204 => {
                p.need(8)?;
                say!(self, "\n\t    Cable-range: {}-{}, Router-ID {}", p.u16(0)?, p.u16(2)?, p.u32(4)?);
            }
            _ => {}
        }
        Ok(())
    }

    /// The system that a route is from, which is before the tag at `tag`, and the protocol that it had there.
    fn eigrp_origin(&mut self, p: Part<'_>, protocol: u8, flags: u8, tag: usize) -> Done {
        say!(self, ", origin-as {}, origin-proto ", p.u32(tag - 4)?);
        self.named(ORIGINS, protocol, "unknown");
        say!(self, ", flags [0x{flags:02x}], tag 0x{:08x}", p.u32(tag)?);
        Ok(())
    }

    /// The metric in its first form (section 6.9.1.2).
    fn eigrp_metric(&mut self, p: Part<'_>) -> Done {
        p.need(14)?;
        say!(self, "\n\t      delay {} ms, bandwidth {} Kbps", p.u32(0)? / 100, p.u32(4)?);
        say!(self, ", mtu {}, hop {}, reliability {}", p.u24(8)?, p.u8(11)?, p.u8(12)?);
        say!(self, ", load {}", p.u8(13)?);
        Ok(())
    }
}
