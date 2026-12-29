//! What keeps a local network going: ARP (RFC 826, RFC 903), spanning trees (IEEE 802.1D and
//! 802.1Q), LLDP (IEEE 802.1AB), loopback frames, and MPLS labels (RFC 3032).
use super::*;

impl Show {
    pub(super) fn arp(&mut self, p: Part<'_>) -> Done {
        const HARDWARE: &[(u32, &str)] = &[
            (1, "Ethernet"),
            (6, "TokenRing"),
            (7, "ArcNet"),
            (15, "FrameRelay"),
            (23, "Strip"),
            (24, "IEEE 1394"),
            (32, "InfiniBand"),
        ];
        self.proto = "arp";
        p.need(8)?;
        let (hardware, protocol, action) = (p.u16(0)?, p.u16(2)?, p.u16(6)?);
        let (h, n) = (usize::from(p.u8(4)?), usize::from(p.u8(5)?));
        p.need(8 + 2 * h + 2 * n)?;
        if !self.opt.ether {
            self.o.s("ARP, ");
        }
        let four = matches!(protocol, 0x0800 | 0x1000) && n == 4;
        if !four || h == 0 || self.opt.verbose > 0 {
            self.named(HARDWARE, hardware, "Unknown Hardware (%)");
            say!(self, " (len {h}), ");
            match protocol {
                0x0800 | 0x1000 => self.o.s("IPv4"),
                0x86dd => self.o.s("IPv6"),
                _ => say!(self, "Unknown Protocol (0x{protocol:04x})"),
            }
            say!(self, " (len {n})");
            if self.opt.verbose == 0 {
                say!(self, ", length {}", p.len);
                return Ok(());
            }
            self.o.s(", ");
        }
        let (sender, from, target, to) = (
            p.get(8, h)?,
            p.get(8 + h, n)?,
            p.get(8 + h + n, h)?,
            p.get(8 + 2 * h + n, n)?,
        );
        let address = |show: &mut Self, address: &[u8]| match address.try_into() {
            _ if !matches!(protocol, 0x0800 | 0x1000) => show.o.s("<wrong proto type>"),
            Ok(address) => show.ip4(address),
            Err(_) => show.o.s("<wrong len>"),
        };
        match action {
            1 => {
                self.o.s("Request who-has ");
                address(self, to);
                if target.iter().any(|b| *b != 0) {
                    self.o.s(" (");
                    self.mac(target);
                    self.o.c(b')');
                }
                self.o.s(" tell ");
                address(self, from);
            }
            2 => {
                self.o.s("Reply ");
                address(self, from);
                self.o.s(" is-at ");
                self.mac(sender);
            }
            3 | 8 => {
                self.o.s(if action == 3 {
                    "Reverse Request who-is "
                } else {
                    "Inverse Request who-is "
                });
                self.mac(target);
                self.o.s(" tell ");
                self.mac(sender);
            }
            4 => {
                self.o.s("Reverse Reply ");
                self.mac(target);
                self.o.s(" at ");
                address(self, to);
            }
            9 => {
                self.o.s("Inverse Reply ");
                self.mac(sender);
                self.o.s(" at ");
                address(self, from);
            }
            _ => {
                match action {
                    10 => self.o.s("NACK Reply "),
                    _ => say!(self, "Unknown ({action}) "),
                }
                self.dump(p);
                return Ok(());
            }
        }
        self.o.s(", length ");
        self.o.dec(p.len as u64);
        Ok(())
    }

    /// The configuration test protocol. Its numbers have the low byte first.
    pub(super) fn loopback(&mut self, p: Part<'_>) -> Done {
        self.proto = "loopback";
        self.o.s("Loopback");
        let little = |at: usize| p.array(at).map(u16::from_le_bytes);
        if p.len < 2 {
            return self.invalid();
        }
        let skip = little(0)?;
        say!(self, ", skipCount {skip}");
        if skip % 8 != 0 {
            self.o.s(" (bogus)");
        }
        let at = 2 + usize::from(skip);
        if skip % 8 != 0 || at > p.len || p.len < at + 2 {
            return self.invalid();
        }
        let action = little(at)?;
        let rest = p.skip(at + 2);
        self.o.s(", ");
        match action {
            1 if rest.len >= 2 => {
                say!(
                    self,
                    "Reply, receipt number {}, data ({} octets)",
                    little(at + 2)?,
                    rest.len - 2
                );
            }
            2 if rest.len >= 6 => {
                self.o.s("Forward Data, forwarding address ");
                let to = rest.get(0, 6)?;
                self.mac(to);
                say!(self, ", data ({} octets)", rest.len - 6);
            }
            1 => {
                self.o.s("Reply");
                return self.invalid();
            }
            2 => {
                self.o.s("Forward Data");
                return self.invalid();
            }
            _ => say!(self, " invalid ({action})"),
        }
        Ok(())
    }

    pub(super) fn mpls(&mut self, mut p: Part<'_>) -> Done {
        self.proto = "mpls";
        self.o.s("MPLS");
        let verbose = self.opt.verbose > 0;
        let mut first = true;
        let mut label;
        loop {
            if p.len < 4 {
                return self.invalid();
            }
            let entry = p.u32(0)?;
            p = p.skip(4);
            label = entry >> 12;
            self.o.s(if verbose && !first {
                "\n\t(label "
            } else {
                " (label "
            });
            first = false;
            self.o.dec(label);
            if verbose {
                match label {
                    0 => self.o.s(" (IPv4 explicit NULL)"),
                    1 => self.o.s(" (router alert)"),
                    2 => self.o.s(" (IPv6 explicit NULL)"),
                    3 => self.o.s(" (implicit NULL)"),
                    4..16 => self.o.s(" (rsvd)"),
                    _ => {}
                }
            }
            say!(self, ", tc {}", entry >> 9 & 7);
            if entry & 0x100 != 0 {
                self.o.s(", [S]");
            }
            say!(self, ", ttl {})", entry & 255);
            if entry & 0x100 != 0 {
                break;
            }
        }
        if p.len == 0 {
            return Ok(());
        }
        // The two labels that name the version, and the first byte otherwise.
        match (label, p.u8(0)?) {
            (0 | 3, _) | (_, 0x45..=0x4f) => {
                self.o.s(if verbose { "\n\t" } else { " " });
                self.ipv4(p)
            }
            (2, _) | (_, 0x60..=0x6f) => {
                self.o.s(if verbose { "\n\t" } else { " " });
                self.ipv6(p)
            }
            _ => {
                if self.has_dump() {
                    return Ok(());
                }
                self.dump(p);
                Ok(())
            }
        }
    }

    /// Spanning tree messages. The multiple spanning tree one has a message for every tree.
    pub(super) fn stp(&mut self, p: Part<'_>) -> Done {
        self.proto = "stp";
        if p.len < 4 {
            return Err(Cut);
        }
        if p.u16(0)? != 0 {
            say!(self, "unknown STP version, length {}", p.len);
            return Ok(());
        }
        const VERSIONS: &[(u32, &str)] =
            &[(0, "802.1d"), (2, "802.1w"), (3, "802.1s"), (4, "802.1aq")];
        const KINDS: &[(u32, &str)] = &[(0, "Config"), (2, "Rapid STP"), (0x80, "Topology Change")];
        let version = p.u8(2)?;
        self.o.s("STP ");
        self.named(VERSIONS, version, "Unknown STP protocol (0x");
        if name_of(VERSIONS, version.into()).is_none() {
            say!(self, "{version:02x})");
            return Ok(());
        }
        let kind = p.u8(3)?;
        self.o.s(", ");
        match name_of(KINDS, kind.into()) {
            Some(name) => self.o.s(name),
            None => say!(self, "Unknown BPDU Type (0x{kind:02x})"),
        }
        match (version, kind) {
            (_, 0x80) => Ok(()),
            (0 | 2.., 0) | (2, 2) => {
                if p.len < if kind == 2 { 36 } else { 35 } {
                    return self.invalid();
                }
                self.stp_bridge(p)
            }
            (3 | 4, 2) => {
                if p.len < 35 {
                    return self.invalid();
                }
                // A bridge that has rapid trees only is in the network.
                let tail = if p.len >= 38 { p.size(36)? } else { 0 };
                if p.len < 102 || p.len < 38 + tail {
                    return self.invalid();
                }
                self.stp_multiple(p)
            }
            _ => {
                if self.opt.verbose > 0 {
                    self.o.s("\n\t");
                }
                self.invalid()
            }
        }
    }
    fn stp_flags(&mut self, flags: u8) {
        let names = [
            (1, "Topology change"),
            (2, "Proposal"),
            (0x10, "Learn"),
            (0x20, "Forward"),
            (0x40, "Agreement"),
            (0x80, "Topology change ACK"),
        ];
        self.flags(flags.into(), &names);
    }
    /// The priority of a bridge, and its address.
    fn stp_id(&mut self, p: Part<'_>, at: usize) -> Done {
        let (priority, address) = (p.u16(at)?, p.get(at + 2, 6)?);
        say!(self, "{priority:04x}.");
        self.o.colons(address);
        Ok(())
    }
    /// Times in units of 1/256 of a second.
    fn stp_times(&mut self, p: Part<'_>) -> Done {
        for (name, at) in [
            ("\n\tmessage-age ", 27),
            (", max-age ", 29),
            (", hello-time ", 31),
            (", forwarding-delay ", 33),
        ] {
            say!(self, "{name}{:.2}s", f64::from(p.u16(at)?) / 256.0);
        }
        Ok(())
    }
    fn stp_bridge(&mut self, p: Part<'_>) -> Done {
        let flags = p.u8(4)?;
        self.o.s(", Flags ");
        self.stp_flags(flags);
        self.o.s(", bridge-id ");
        self.stp_id(p, 17)?;
        say!(self, ".{:04x}, length {}", p.u16(25)?, p.len);
        if self.opt.verbose == 0 {
            return Ok(());
        }
        self.stp_times(p)?;
        self.o.s("\n\troot-id ");
        self.stp_id(p, 5)?;
        say!(self, ", root-pathcost {}", p.u32(13)?);
        if p.u8(3)? == 2 {
            say!(self, ", port-role {}", ROLES[usize::from(flags >> 2 & 3)]);
        }
        Ok(())
    }
    fn stp_multiple(&mut self, p: Part<'_>) -> Done {
        let flags = p.u8(4)?;
        self.o.s(", CIST Flags ");
        self.stp_flags(flags);
        say!(self, ", length {}", p.len);
        if self.opt.verbose == 0 {
            return Ok(());
        }
        say!(
            self,
            "\n\tport-role {}, CIST root-id ",
            ROLES[usize::from(flags >> 2 & 3)]
        );
        self.stp_id(p, 5)?;
        say!(
            self,
            ", CIST ext-pathcost {}\n\tCIST regional-root-id ",
            p.u32(13)?
        );
        self.stp_id(p, 17)?;
        say!(self, ", CIST port-id {:04x},", p.u16(25)?);
        self.stp_times(p)?;
        let tail = p.size(36)?;
        say!(self, "\n\tv3len {tail}, MCID Name ");
        let name = p.get(39, 32)?;
        self.o
            .text(&name[..name.iter().position(|b| *b == 0).unwrap_or(32)]);
        say!(self, ", rev {},\n\t\tdigest ", p.u16(71)?);
        self.o.hexes(p.get(73, 16)?);
        say!(
            self,
            ", CIST int-root-pathcost {},\n\tCIST bridge-id ",
            p.u32(89)?
        );
        self.stp_id(p, 93)?;
        say!(self, ", CIST remaining-hops {}", p.u8(101)?);
        let mut at = 102;
        while at + 16 <= 38 + tail {
            let flags = p.u8(at)?;
            say!(self, "\n\tMSTI {}, Flags ", p.u16(at + 1)? & 0xfff);
            self.stp_flags(flags);
            say!(
                self,
                ", port-role {}\n\t\tMSTI regional-root-id ",
                ROLES[usize::from(flags >> 2 & 3)]
            );
            self.stp_id(p, at + 1)?;
            say!(
                self,
                ", pathcost {}\n\t\tMSTI bridge-prio {}",
                p.u32(at + 9)?,
                p.u8(at + 13)? >> 4
            );
            say!(
                self,
                ", port-prio {}, hops {}",
                p.u8(at + 14)? >> 4,
                p.u8(at + 15)?
            );
            at += 16;
        }
        Ok(())
    }

    pub(super) fn lldp(&mut self, whole: Part<'_>) -> Done {
        const NAMES: [&str; 9] = [
            "End",
            "Chassis ID",
            "Port ID",
            "Time to Live",
            "Port Description",
            "System Name",
            "System Description",
            "System Capabilities",
            "Management Address",
        ];
        const ABLE: &[(u32, &str)] = &[
            (1, "Other"),
            (2, "Repeater"),
            (4, "Bridge"),
            (8, "WLAN AP"),
            (16, "Router"),
            (32, "Telephone"),
            (64, "Docsis"),
            (128, "Station Only"),
        ];
        self.proto = "lldp";
        say!(self, "LLDP, length {}", whole.len);
        let verbose = self.opt.verbose;
        let mut at = 0;
        while at + 2 <= whole.len {
            let head = whole.u16(at)?;
            let (kind, size) = (head >> 9, usize::from(head & 0x1ff));
            let p = whole.slice(at + 2, size);
            at += 2 + size;
            if verbose > 0 {
                let name = NAMES.get(usize::from(kind)).copied();
                say!(
                    self,
                    "\n\t{} TLV ({kind}), length {size}",
                    name.unwrap_or(if kind == 127 {
                        "Organization specific"
                    } else {
                        "Unknown"
                    })
                );
            }
            p.need(size)?;
            if p.len < size {
                return Err(Cut);
            }
            let mut decoded = true;
            match kind {
                0 => return Ok(()),
                1 | 2 => {
                    if verbose > 0 && size > 0 {
                        if size < 2 {
                            return Err(Cut);
                        }
                        decoded = self.lldp_name(p, kind == 1)?;
                    }
                }
                3 => {
                    if verbose > 0 {
                        if size < 2 {
                            return Err(Cut);
                        }
                        say!(self, ": TTL {}s", p.u16(0)?);
                    }
                }
                4 if verbose > 0 && size > 0 => {
                    self.o.s(": ");
                    self.o.text(p.d);
                }
                // The name of the system is all that a short line has.
                5 => {
                    self.o.s(": ");
                    self.o.text(p.d);
                }
                6 if verbose > 0 && size > 0 => {
                    self.o.s("\n\t  ");
                    self.o.text(p.d);
                }
                7 if verbose > 0 => {
                    if size < 4 {
                        return Err(Cut);
                    }
                    for (name, at) in [("System ", 0), ("Enabled", 2)] {
                        let able = p.u16(at)?;
                        say!(self, "\n\t  {name} Capabilities ");
                        self.flags(able.into(), ABLE);
                        say!(self, " (0x{able:04x})");
                    }
                }
                8 if verbose > 0 && size > 0 => self.lldp_management(p)?,
                127 if verbose > 0 => decoded = self.lldp_organization(p)?,
                4 | 6..=8 | 127 => {}
                _ => decoded = false,
            }
            if verbose > 1 || verbose > 0 && !decoded {
                self.dump_under("\n\t  ", p, usize::MAX);
            }
        }
        Ok(())
    }
    /// What names the machine, or its port. `false`: show the bytes too.
    fn lldp_name(&mut self, p: Part<'_>, chassis: bool) -> Done<bool> {
        const CHASSIS: &[(u32, &str)] = &[
            (1, "Chassis component"),
            (2, "Interface alias"),
            (3, "Port component"),
            (4, "MAC address"),
            (5, "Network address"),
            (6, "Interface name"),
            (7, "Local"),
        ];
        const PORT: &[(u32, &str)] = &[
            (1, "Interface alias"),
            (2, "Port component"),
            (3, "MAC address"),
            (4, "Network Address"),
            (5, "Interface Name"),
            (6, "Agent circuit ID"),
            (7, "Local"),
        ];
        let kind = p.u8(0)?;
        self.o.s("\n\t  Subtype ");
        self.named(if chassis { CHASSIS } else { PORT }, kind, "Unknown");
        say!(self, " ({kind}): ");
        let value = p.skip(1);
        match kind {
            _ if u32::from(kind) == 3 + u32::from(chassis) => {
                if value.len < 6 {
                    return Err(Cut);
                }
                self.mac(value.get(0, 6)?);
            }
            _ if u32::from(kind) == 4 + u32::from(chassis) => self.network_address(value)?,
            1..=7 => self.o.text(value.d),
            _ => return Ok(false),
        }
        Ok(true)
    }
    fn network_address(&mut self, p: Part<'_>) -> Done {
        const FAMILIES: &[(u32, &str)] = &[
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
            (16, "DNS"),
            (17, "Distinguished"),
            (18, "AS Number"),
            (25, "L2VPN"),
        ];
        let family = p.u8(0)?;
        self.o.s("AFI ");
        self.named(FAMILIES, family, "Unknown");
        say!(self, " ({family})");
        match family {
            1 if p.len >= 5 => {
                self.o.s(": ");
                self.ip4(p.array(1)?);
            }
            2 if p.len >= 17 => {
                self.o.s(": ");
                self.ip6(p.array(1)?);
            }
            6 if p.len >= 7 => {
                self.o.s(": ");
                self.mac(p.get(1, 6)?);
            }
            1 | 2 | 6 => return Err(Cut),
            _ => self.o.s(", no AF printer !"),
        }
        Ok(())
    }
    fn lldp_management(&mut self, p: Part<'_>) -> Done {
        let size = usize::from(p.u8(0)?);
        if size == 0 || 1 + size > p.len {
            return Err(Cut);
        }
        say!(self, "\n\t  Management Address length {size}, ");
        self.network_address(p.slice(1, size))?;
        let rest = p.skip(1 + size);
        if rest.len < 5 {
            return Err(Cut);
        }
        let kind = rest.u8(0)?;
        self.o.s("\n\t  ");
        self.named(
            &[(2, "Interface Index"), (3, "System Port Number")],
            kind,
            "Unknown",
        );
        say!(self, " Interface Numbering ({kind}): {}", rest.u32(1)?);
        if rest.len > 5 {
            let size = rest.u8(5)?;
            if size > 0 {
                say!(self, "\n\t  OID length {size}");
                self.o.text(rest.get(6, size.into())?);
            }
        }
        Ok(())
    }
    /// What IEEE 802.1, IEEE 802.3, and the phone makers added. `false`: show the bytes too.
    fn lldp_organization(&mut self, p: Part<'_>) -> Done<bool> {
        const BRIDGES: &[(u32, &str)] = &[
            (1, "Port VLAN Id"),
            (2, "Port and Protocol VLAN ID"),
            (3, "VLAN name"),
            (4, "Protocol Identity"),
            (7, "Link aggregation"),
            (8, "Congestion Notification"),
            (9, "ETS Configuration"),
            (10, "ETS Recommendation"),
            (11, "Priority Flow Control Configuration"),
            (12, "Application Priority"),
            (13, "EVB"),
            (14, "CDCP"),
        ];
        const ETHERNET: &[(u32, &str)] = &[
            (1, "MAC/PHY configuration/status"),
            (2, "Power via MDI"),
            (3, "Link aggregation"),
            (4, "Max frame size"),
        ];
        const PHONES: &[(u32, &str)] = &[
            (1, "LLDP-MED Capabilities"),
            (2, "Network policy"),
            (3, "Location identification"),
            (4, "Extended power-via-MDI"),
            (5, "Inventory - hardware revision"),
            (6, "Inventory - firmware revision"),
            (7, "Inventory - software revision"),
            (8, "Inventory - serial number"),
            (9, "Inventory - manufacturer name"),
            (10, "Inventory - model name"),
            (11, "Inventory - asset ID"),
        ];
        const INVENTORY: [&str; 7] = [
            "Hardware revision",
            "Firmware revision",
            "Software revision",
            "Serial number",
            "Manufacturer name",
            "Model name",
            "Asset ID",
        ];
        const LINK: &[(u32, &str)] = &[(1, "supported"), (2, "enabled")];
        if p.len < 4 {
            return Err(Cut);
        }
        let (oui, kind) = (p.u24(0)?, p.u8(3)?);
        self.o.s(": OUI ");
        self.oui(oui);
        let table = match oui {
            0x80c2 => BRIDGES,
            0x120f => ETHERNET,
            0x12bb => PHONES,
            _ => return Ok(false),
        };
        self.o.s("\n\t  ");
        self.named(table, kind, "unknown");
        say!(self, " Subtype ({kind})");
        let v = p.skip(4);
        match (oui, kind) {
            (0x80c2, 1) if v.len >= 2 => say!(self, "\n\t    port vlan id (PVID): {}", v.u16(0)?),
            (0x80c2, 2) if v.len >= 3 => {
                let flags = v.u8(0)?;
                say!(
                    self,
                    "\n\t    port and protocol vlan id (PPVID): {}, flags ",
                    v.u16(1)?
                );
                self.flags(flags.into(), &[(2, "supported"), (4, "enabled")]);
                say!(self, " (0x{flags:02x})");
            }
            (0x80c2, 3) if v.len >= 3 => {
                say!(self, "\n\t    vlan id (VID): {}", v.u16(0)?);
                let size = usize::from(v.u8(2)?);
                if 3 + size > v.len {
                    return Ok(false);
                }
                self.o.s("\n\t    vlan name: ");
                self.o.text(v.get(3, size)?);
            }
            (0x80c2, 4) if v.len >= 1 => {
                let size = usize::from(v.u8(0)?);
                if 1 + size > v.len {
                    return Ok(false);
                }
                self.o.s("\n\t    protocol identity: ");
                self.o.text(v.get(1, size)?);
            }
            (0x80c2, 7) | (0x120f, 3) if v.len >= 5 => {
                self.o.s("\n\t    aggregation status ");
                self.flags(v.u8(0)?.into(), LINK);
                say!(self, ", aggregation port ID {}", v.u32(1)?);
            }
            (0x120f, 1) if v.len >= 5 => {
                let (status, able, medium) = (v.u8(0)?, v.u16(1)?, v.u16(3)?);
                self.o.s("\n\t    autonegotiation ");
                self.flags(status.into(), LINK);
                say!(self, " (0x{status:02x})\n\t    PMD autoneg capability ");
                if able == 0 {
                    self.o.s("[unknown]");
                } else {
                    self.flags(able.into(), SPEEDS);
                }
                say!(self, " (0x{able:04x})\n\t    MAU type ");
                self.o
                    .s(MEDIA.get(usize::from(medium)).unwrap_or(&"unknown"));
                say!(self, " (0x{medium:04x})");
            }
            (0x120f, 2) if v.len >= 3 => {
                self.o.s("\n\t    MDI power support ");
                self.flags(
                    v.u8(0)?.into(),
                    &[
                        (1, "PSE"),
                        (2, "supported"),
                        (4, "enabled"),
                        (8, "can be controlled"),
                    ],
                );
                self.o.s(", power pair ");
                self.named(&[(1, "signal"), (2, "spare")], v.u8(1)?, "unknown");
                self.o.s(", power class ");
                let classes = [
                    (1, "class0"),
                    (2, "class1"),
                    (3, "class2"),
                    (4, "class3"),
                    (5, "class4"),
                ];
                self.named(&classes, v.u8(2)?, "unknown");
            }
            (0x120f, 4) if v.len >= 2 => say!(self, "\n\t    MTU size {}", v.u16(0)?),
            (0x12bb, 1) if v.len >= 3 => {
                let able = v.u16(0)?;
                self.o.s("\n\t    Media capabilities ");
                let names = [
                    (1, "LLDP-MED capabilities"),
                    (2, "network policy"),
                    (4, "location identification"),
                    (8, "extended power via MDI-PSE"),
                    (16, "extended power via MDI-PD"),
                    (32, "Inventory"),
                ];
                self.flags(able.into(), &names);
                say!(self, " (0x{able:04x})\n\t    Device type [");
                let kinds = [
                    (1, "endpoint class 1"),
                    (2, "endpoint class 2"),
                    (3, "endpoint class 3"),
                    (4, "network connectivity"),
                ];
                self.named(&kinds, v.u8(2)?, "unknown");
                say!(self, "] (0x{:02x})", v.u8(2)?);
            }
            (0x12bb, 2) if v.len >= 4 => {
                let kinds = [
                    (1, "voice"),
                    (2, "voice signaling"),
                    (3, "guest voice"),
                    (4, "guest voice signaling"),
                    (5, "softphone voice"),
                    (6, "video conferencing"),
                    (7, "streaming video"),
                    (8, "video signaling"),
                ];
                let (kind, policy) = (v.u8(0)?, v.u24(1)?);
                self.o.s("\n\t    Application type [");
                self.named(&kinds, kind, "none");
                say!(self, "] (0x{kind:02x}), Flags ");
                self.flags(
                    policy >> 16,
                    &[(0x80, "Unknown"), (0x40, "Tagged"), (0x20, "reserved")],
                );
                say!(self, "\n\t    Vlan id {}", policy >> 9 & 0xfff);
                say!(
                    self,
                    ", L2 priority {}, DSCP value {}",
                    policy >> 6 & 7,
                    policy & 63
                );
            }
            (0x12bb, 5..=11) => {
                say!(self, "\n\t  {} ", INVENTORY[usize::from(kind - 5)]);
                self.o.text(v.d);
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
}

const ROLES: [&str; 4] = ["Unknown", "Alternate", "Root", "Designated"];
/// What a port offers (IEEE 802.3, 79.3.1.2).
const SPEEDS: &[(u32, &str)] = &[
    (0x4000, "10BASE-T hdx"),
    (0x2000, "10BASE-T fdx"),
    (0x1000, "100BASE-T4"),
    (0x0800, "100BASE-TX hdx"),
    (0x0400, "100BASE-TX fdx"),
    (0x0200, "100BASE-T2 hdx"),
    (0x0100, "100BASE-T2 fdx"),
    (0x0080, "Pause for fdx links"),
    (0x0040, "Asym PAUSE for fdx"),
    (0x0020, "Sym PAUSE for fdx"),
    (0x0010, "Asym and Sym PAUSE for fdx"),
    (0x0008, "1000BASE-{X LX SX CX} hdx"),
    (0x0004, "1000BASE-{X LX SX CX} fdx"),
    (0x0002, "1000BASE-T hdx"),
    (0x0001, "1000BASE-T fdx"),
];
/// Kinds of medium (RFC 4836).
const MEDIA: [&str; 41] = [
    "Unknown",
    "AUI",
    "10BASE_5",
    "FOIRL",
    "10BASE2",
    "10BASET duplex mode unknown",
    "10BASEFP",
    "10BASEFB",
    "10BASEFL duplex mode unknown",
    "10BROAD36",
    "10BASET hdx",
    "10BASET fdx",
    "10BASEFL hdx",
    "10BASEFL fdx",
    "100BASET4",
    "100BASETX hdx",
    "100BASETX fdx",
    "100BASEFX hdx",
    "100BASEFX fdx",
    "100BASET2 hdx",
    "100BASET2 fdx",
    "1000BASEX hdx",
    "1000BASEX fdx",
    "1000BASELX hdx",
    "1000BASELX fdx",
    "1000BASESX hdx",
    "1000BASESX fdx",
    "1000BASECX hdx",
    "1000BASECX fdx",
    "1000BASET hdx",
    "1000BASET fdx",
    "10GBASEX",
    "10GBASELX4",
    "10GBASER",
    "10GBASEER",
    "10GBASELR",
    "10GBASESR",
    "10GBASEW",
    "10GBASEEW",
    "10GBASELW",
    "10GBASESW",
];
