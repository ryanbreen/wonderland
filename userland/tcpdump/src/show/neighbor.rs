//! What a switch tells the neighbor on its link: LACP and markers (IEEE 802.1AX), CDP, and UDLD
//! (RFC 5171).
use super::*;

const SLOW: &[(u32, &str)] = &[(1, "LACP"), (2, "MARKER"), (3, "OAM")];
const STATE: &[(u32, &str)] = &[
    (1, "Activity"),
    (2, "Timeout"),
    (4, "Aggregation"),
    (8, "Synchronization"),
    (16, "Collecting"),
    (32, "Distributing"),
    (64, "Default"),
    (128, "Expired"),
];
const CDP: &[(u32, &str)] = &[
    (1, "Device-ID"),
    (2, "Address"),
    (3, "Port-ID"),
    (4, "Capability"),
    (5, "Version String"),
    (6, "Platform"),
    (7, "Prefixes"),
    (8, "Protocol-Hello option"),
    (9, "VTP Management Domain"),
    (10, "Native VLAN ID"),
    (11, "Duplex"),
    (14, "ATA-186 VoIP VLAN assignment"),
    (15, "ATA-186 VoIP VLAN request"),
    (16, "power consumption"),
    (17, "MTU"),
    (18, "AVVID trust bitmap"),
    (19, "AVVID untrusted ports CoS"),
    (20, "System Name"),
    (21, "System Object ID (not decoded)"),
    (22, "Management Addresses"),
    (23, "Physical Location"),
];
const ABLE: &[(u32, &str)] = &[
    (1, "Router"),
    (2, "Transparent Bridge"),
    (4, "Source Route Bridge"),
    (8, "L2 Switch"),
    (16, "L3 capable"),
    (32, "IGMP snooping"),
    (64, "L1 capable"),
];
const UDLD: &[(u32, &str)] = &[
    (1, "Device-ID TLV"),
    (2, "Port-ID TLV"),
    (3, "Echo TLV"),
    (4, "Message Interval TLV"),
    (5, "Timeout Interval TLV"),
    (6, "Device Name TLV"),
    (7, "Sequence Number TLV"),
];

/// Whether a field of CDP is as long as its layout.
fn cdp_right(kind: u16, len: usize) -> bool {
    match kind {
        4 | 17 => len == 4,
        10 => len == 2,
        11 | 18 | 19 => len == 1,
        14 | 15 => len == 3,
        16 => (1..=3).contains(&len),
        22 => len >= 4,
        23 => len >= 1,
        _ => true,
    }
}

impl Show {
    pub(super) fn slow(&mut self, p: Part<'_>) -> Done {
        self.proto = "slow";
        let short = |show: &mut Self| {
            show.o.s(match show.opt.verbose {
                0 => " (packet is too short)",
                _ => "\n\t\t packet is too short",
            });
        };
        if p.len < 2 {
            short(self);
            return Ok(());
        }
        let kind = p.u8(0)?;
        if kind == 1 || kind == 2 {
            let version = p.u8(1)?;
            self.named(SLOW, kind, "");
            if version != 1 {
                say!(self, " version {version} packet not supported");
                return Ok(());
            }
            say!(self, "v{version}, length {}", p.len);
        } else {
            self.named(SLOW, kind, "unknown (%)");
            say!(self, ", length {}", p.len);
            if self.opt.verbose > 0 || kind != 3 {
                self.dump_under("\n\t", p, p.len);
            }
            return Ok(());
        }
        if self.opt.verbose == 0 {
            return Ok(());
        }
        let mut rest = p.skip(2);
        while rest.len >= 2 {
            let (field, size) = (rest.u8(0)?, usize::from(rest.u8(1)?));
            let name = match (kind, field) {
                (_, 0) => "Terminator",
                (1, 1) => "Actor Information",
                (1, 2) => "Partner Information",
                (1, 3) => "Collector Information",
                (2, 1) => "Marker Information",
                (2, 2) => "Marker Response Information",
                _ => "Unknown",
            };
            say!(self, "\n\t{name} TLV (0x{field:02x}), length {size}");
            if field == 0 {
                return Ok(());
            }
            if size < 2 {
                self.o.s("\n\t    ERROR: illegal length - should be >= 2");
                return Ok(());
            }
            if size > rest.len {
                self.o.s("\n\t\t packet is too short");
                return Ok(());
            }
            let data = rest.slice(2, size - 2);
            let right = match (kind, field) {
                (1, 1 | 2) => 20,
                (1, 3) | (2, 1 | 2) => 16,
                _ => size,
            };
            if size != right {
                say!(self, "\n\t    ERROR: illegal length - should be {right}");
            } else {
                match (kind, field) {
                    (1, 1 | 2) => {
                        self.o.s("\n\t  System ");
                        self.o.colons(data.get(2, 6)?);
                        say!(
                            self,
                            ", System Priority {}, Key {}, Port {}, Port Priority {}",
                            data.u16(0)?,
                            data.u16(8)?,
                            data.u16(12)?,
                            data.u16(10)?
                        );
                        self.o.s("\n\t  State Flags ");
                        self.flags(data.u8(14)?.into(), STATE);
                    }
                    (1, 3) => say!(self, "\n\t  Max Delay {}", data.u16(0)?),
                    (2, 1 | 2) => {
                        self.o.s("\n\t  Request System ");
                        self.o.colons(data.get(2, 6)?);
                        say!(
                            self,
                            ", Request Port {}, Request Transaction ID 0x{:08x}",
                            data.u16(0)?,
                            data.u32(8)?
                        );
                    }
                    _ => {}
                }
            }
            if self.opt.verbose > 1 || name == "Unknown" {
                self.dump_under("\n\t  ", data, data.len);
            }
            data.need(data.len)?;
            rest = rest.skip(size);
        }
        Ok(())
    }

    /// The layout is Cisco's own. It is described at rhyshaden.com/cdp.htm, for one.
    pub(super) fn cdp(&mut self, p: Part<'_>) -> Done {
        self.proto = "cdp";
        if p.len < 4 {
            say!(self, " (packet length {} < 4)", p.len);
            return self.invalid();
        }
        let loud = self.opt.verbose > 0;
        say!(self, "CDPv{}, ttl: {}s", p.u8(0)?, p.u8(1)?);
        if loud {
            say!(
                self,
                ", checksum: 0x{:04x} (unverified), length {}",
                p.u16(2)?,
                p.len
            );
        }
        let mut rest = p.skip(4);
        while rest.len > 0 {
            if rest.len < 4 {
                say!(self, " (remaining packet length {} < 4)", rest.len);
                return self.invalid();
            }
            let (kind, size) = (rest.u16(0)?, rest.size(2)?);
            let name = name_of(CDP, kind.into()).unwrap_or("unknown field type");
            if size < 4 {
                if loud {
                    say!(
                        self,
                        "\n\t{name} (0x{kind:02x}), TLV length: {size} bytes (too short)"
                    );
                } else {
                    say!(self, ", {name} TLV length {size} too short");
                }
                return self.invalid();
            }
            if size > rest.len {
                say!(self, " (TLV length {size} > {})", rest.len);
                return self.invalid();
            }
            let data = rest.slice(4, size - 4);
            let right = cdp_right(kind, data.len);
            if loud {
                let many = if data.len == 1 { "" } else { "s" };
                say!(
                    self,
                    "\n\t{name} (0x{kind:02x}), value length: {} byte{many}: ",
                    data.len
                );
                if right {
                    self.cdp_field(kind, data)?;
                }
            }
            if !right {
                self.o.s(" (malformed TLV)");
            }
            if loud {
                if !right || name == "unknown field type" {
                    self.dump_under("\n\t  ", data, data.len);
                }
            } else if kind == 1 {
                self.o.s(", Device-ID '");
                self.o.text(data.get(0, data.len)?);
                self.o.c(b'\'');
            }
            data.need(data.len)?;
            rest = rest.skip(size);
        }
        if !loud {
            say!(self, ", length {}", p.len);
        }
        Ok(())
    }
    fn cdp_field(&mut self, kind: u16, p: Part<'_>) -> Done {
        match kind {
            1 | 3 | 6 | 9 | 20 => {
                self.o.c(b'\'');
                self.o.text(p.get(0, p.len)?);
                self.o.c(b'\'');
            }
            2 | 22 => return self.cdp_addresses(p),
            4 => {
                let able = p.u32(0)?;
                say!(self, "(0x{able:08x}): ");
                self.bits(able, ABLE);
            }
            5 => {
                self.o.s("\n\t  ");
                for byte in p.get(0, p.len)? {
                    match byte {
                        b'\n' => self.o.s("\n\t  "),
                        byte => self.o.safe(*byte),
                    }
                }
            }
            7 if p.len % 5 != 0 => {
                say!(self, " [length {} is not a multiple of 5]", p.len);
            }
            7 => {
                say!(self, " IPv4 Prefixes ({}):", p.len / 5);
                for i in 0..p.len / 5 {
                    self.o.c(b' ');
                    self.ip4(p.array(i * 5)?);
                    say!(self, "/{}", p.u8(i * 5 + 4)?);
                }
            }
            10 => say!(self, "{}", p.u16(0)?),
            11 => self.o.s(if p.u8(0)? != 0 { "full" } else { "half" }),
            14 | 15 => say!(self, "app {}, vlan {}", p.u8(0)?, p.u16(1)?),
            16 => {
                let bytes = p.get(0, p.len)?;
                let watts = bytes.iter().fold(0, |all, b| all << 8 | u32::from(*b));
                say!(self, "{:.2}W", f64::from(watts) / 1000.0);
            }
            17 => say!(self, "{} bytes", p.u32(0)?),
            18 | 19 => say!(self, "0x{:02x}", p.u8(0)?),
            23 => {
                say!(self, "0x{:02x}", p.u8(0)?);
                if p.len > 1 {
                    self.o.c(b'/');
                    self.o.text(p.get(1, p.len - 1)?);
                }
            }
            _ => {}
        }
        Ok(())
    }
    fn cdp_addresses(&mut self, p: Part<'_>) -> Done {
        if p.len < 4 {
            self.o.s(" (not enough space for num)");
            return Ok(());
        }
        let count = p.u32(0)?;
        let mut rest = p.skip(4);
        // A count that the field has no room for ends with the first that is not there.
        for left in (1..=count).rev() {
            let missing = |show: &mut Self, what| {
                say!(show, " (not enough space for {what})");
                Ok(())
            };
            if left < count {
                self.o.c(b' ');
            }
            if rest.len < 2 {
                return missing(self, "PT+PL");
            }
            let (kind, size) = (rest.u8(0)?, usize::from(rest.u8(1)?));
            if rest.len < 2 + size + 2 {
                return missing(self, "P+AL");
            }
            let protocol = rest.get(2, size)?;
            let long = rest.size(2 + size)?;
            if rest.len < 4 + size + long {
                return missing(self, "A");
            }
            let host = rest.get(4 + size, long)?;
            match (kind, protocol, host.try_into(), host.try_into()) {
                (1, [0xcc], Ok(four), _) => {
                    say!(self, "IPv4 ({left}) ");
                    self.ip4(four);
                }
                (2, [0xaa, 0xaa, 3, 0, 0, 0, 0x86, 0xdd], _, Ok(six)) => {
                    say!(self, "IPv6 ({left}) ");
                    self.ip6(six);
                }
                _ => {
                    say!(self, "pt=0x{kind:02x}, pl={size}, pb=");
                    for byte in protocol {
                        say!(self, " {byte:02x}");
                    }
                    say!(self, ", al={long}, a=");
                    for byte in host {
                        say!(self, " {byte:02x}");
                    }
                }
            }
            rest = rest.skip(4 + size + long);
        }
        Ok(())
    }

    pub(super) fn udld(&mut self, p: Part<'_>) -> Done {
        self.proto = "udld";
        if p.len < 4 {
            return self.invalid();
        }
        let (first, flags) = (p.u8(0)?, p.u8(1)?);
        let code = first & 31;
        say!(self, "UDLDv{}, Code ", first >> 5);
        let codes = [
            (1, "Probe message"),
            (2, "Echo message"),
            (3, "Flush message"),
        ];
        self.named(&codes, code, "Reserved");
        say!(self, " ({code}), Flags ");
        let names = [
            (1, "RT"),
            (2, "RSY"),
            (4, "MBZ-2"),
            (8, "MBZ-3"),
            (16, "MBZ-4"),
            (32, "MBZ-5"),
            (64, "MBZ-6"),
            (128, "MBZ-7"),
        ];
        self.flags(flags.into(), &names);
        say!(self, " (0x{flags:02x}), length {}", p.len);
        if self.opt.verbose == 0 {
            return p.need(4);
        }
        say!(self, "\n\tChecksum 0x{:04x} (unverified)", p.u16(2)?);
        let mut rest = p.skip(4);
        while rest.len > 0 {
            if rest.len < 4 {
                return self.invalid();
            }
            let (kind, size) = (rest.u16(0)?, rest.size(2)?);
            self.o.s("\n\t");
            self.named(UDLD, kind, "Unknown");
            say!(self, " (0x{kind:04x}) TLV, length {size}");
            let right = match kind {
                4 | 5 => size == 5,
                7 => size == 8,
                _ => size > 4,
            };
            if !right || size > rest.len {
                return self.invalid();
            }
            let data = rest.slice(4, size - 4);
            match kind {
                1 | 2 | 6 => {
                    self.o.s(", ");
                    self.word(data.get(0, data.len)?);
                }
                3 => {
                    self.o.s(", ");
                    self.o.text(data.get(0, data.len)?);
                }
                4 | 5 => say!(self, ", {}s", data.u8(0)?),
                7 => say!(self, ", {}", data.u32(0)?),
                _ => {}
            }
            rest = rest.skip(size);
        }
        Ok(())
    }
}
