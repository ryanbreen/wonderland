//! Link layers: what stands in front of the network protocol in each kind of capture.
use super::{names::ETHERTYPES, *};
use crate::links::*;

/// Whether frames of this kind are decoded. Others can only be written.
pub fn known(link: u16) -> bool {
    matches!(
        link,
        ETHERNET
            | RAW
            | IPV4
            | IPV6
            | NULL
            | LOOP
            | COOKED
            | COOKED2
            | PPP
            | PPP_ETHER
            | WIFI
            | RADIOTAP
            | LOCALTALK
            | PPP_SERIAL
            | C_HDLC
            | PFLOG
            | NFLOG
            | PRISM
            | PPI
            | USB
            | USB_MAPPED
    )
}

impl Show {
    /// Show a frame, and say how long its link header is.
    pub(super) fn link(&mut self, link: u16, p: Part<'_>) -> Done<usize> {
        match link {
            ETHERNET => self.ethernet(p),
            RAW | IPV4 | IPV6 => {
                self.proto = "raw";
                if self.opt.ether {
                    self.o.s("ip: ");
                }
                self.ip_any(p).map(|()| 0)
            }
            NULL | LOOP => self.loopback_family(p, link),
            COOKED => self.cooked(p),
            COOKED2 => self.cooked2(p),
            PPP => self.ppp_frame(p),
            PPP_ETHER => self.pppoe(p).map(|()| 0),
            WIFI => self.wifi(p, false).map(|n| n.min(p.d.len())),
            RADIOTAP => self.radiotap(p),
            LOCALTALK => self.localtalk(p),
            PPP_SERIAL => self.ppp_serial(p),
            C_HDLC => self.cisco(p),
            PFLOG => self.pflog(p),
            NFLOG => self.nflog(p),
            PRISM => self.prism(p),
            PPI => self.ppi(p),
            USB => self.usb(p, 48),
            USB_MAPPED => self.usb(p, 64),
            _ => Err(Cut),
        }
    }

    /// Whether the bytes come below anyway, or are not wanted.
    pub(super) fn has_dump(&self) -> bool {
        let Options {
            quiet,
            ascii,
            hex,
            both,
            ..
        } = self.opt;
        quiet || ascii + hex + both > 0
    }
    /// The bytes of a payload that has no decoder.
    pub(super) fn undecoded(&mut self, p: Part<'_>) {
        if !self.has_dump() {
            self.dump(p);
        }
    }

    pub(super) fn ethernet(&mut self, whole: Part<'_>) -> Done<usize> {
        self.deeper(|show| show.ethernet_frame(whole))
    }
    fn ethernet_frame(&mut self, whole: Part<'_>) -> Done<usize> {
        self.proto = "ether";
        if whole.len < 14 || whole.d.len() < 14 {
            return Err(Cut);
        }
        let mut kind = whole.u16(12)?;
        let mut at = 14;
        let told = self.opt.ether;
        if told {
            self.ethernet_header(whole, kind, whole.len);
        }
        let outer = self.header.is_none();
        loop {
            let p = whole.skip(at);
            if outer {
                self.header = Some(at.min(whole.d.len()));
            }
            match kind {
                0..=1500 => {
                    // The frame says how long it is. What follows is there to fill it.
                    let n = usize::from(kind);
                    let inner = p.limit(n);
                    self.llc(inner, Some(whole))?;
                    return Ok(self.header.unwrap_or(at));
                }
                0x8100 | 0x88a8 | 0x9100 | 0x9200 => {
                    self.proto = "vlan";
                    if p.len < 4 {
                        return Err(Cut);
                    }
                    let tag = p.u16(0)?;
                    kind = p.u16(2)?;
                    at += 4;
                    if told {
                        self.vlan_tag(tag);
                        if kind > 1500 {
                            self.kind_of(kind);
                        }
                    }
                }
                _ => {
                    if !self.ethertype(kind, p)? {
                        if !told {
                            self.ethernet_header(whole, kind, whole.len);
                        }
                        self.undecoded(p);
                    }
                    return Ok(at);
                }
            }
        }
    }
    fn vlan_tag(&mut self, tag: u16) {
        say!(
            self,
            "vlan {}, p {}{}, ",
            tag & 0xfff,
            tag >> 13,
            if tag & 0x1000 != 0 { ", DEI" } else { "" }
        );
    }
    fn kind_of(&mut self, kind: u16) {
        match (name_of(ETHERTYPES, kind.into()), self.opt.quiet) {
            (Some(name), true) => say!(self, "{name}, "),
            (None, true) => say!(self, "Unknown Ethertype (0x{kind:04x}), "),
            (name, false) => {
                self.o.s("ethertype ");
                self.o.s(name.unwrap_or("Unknown"));
                self.o.s(" (0x");
                self.o.hex4(kind);
                self.o.s("), ");
            }
        }
    }
    fn ethernet_header(&mut self, p: Part<'_>, kind: u16, length: usize) {
        self.mac(&p.d[6..12]);
        self.o.s(" > ");
        self.mac(&p.d[..6]);
        self.o.s(", ");
        if kind <= 1500 {
            self.o.s("802.3, ");
        } else {
            self.kind_of(kind);
        }
        self.o.s("length ");
        self.o.dec(if kind <= 1500 {
            length.saturating_sub(14).min(kind.into()) as u64
        } else {
            length as u64
        });
        self.o.s(": ");
    }

    /// The protocol that an Ethernet type names, or `false` if it is none that is decoded.
    pub(super) fn ethertype(&mut self, kind: u16, p: Part<'_>) -> Done<bool> {
        match kind {
            0x0800 => self.ipv4(p)?,
            0x86dd => self.ipv6(p)?,
            0x0806 | 0x8035 => self.arp(p)?,
            0x8847 | 0x8848 => self.mpls(p)?,
            0x8863 | 0x8864 => self.pppoe(p)?,
            0x8809 => self.slow(p)?,
            0x880b => {
                self.o.s(": ");
                self.ppp(p)?
            }
            0x888e => self.eapol(p)?,
            0x88cc => self.lldp(p)?,
            0x88f7 => self.ptp(p)?,
            0x00fe => self.iso(p)?,
            0x6003 => self.decnet(p)?,
            0x809b => self.ethertalk(p)?,
            0x80f3 => self.aarp(p)?,
            0x8137 => self.ipx(p, "(NOV-ETHII) ")?,
            0x9000 => self.loopback(p)?,
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// The header in front of the packet goes on for `n` bytes.
    fn behind(&mut self, n: usize) {
        self.header = self.header.map(|at| at + n);
    }

    /// Logical link control (IEEE 802.2). `frame` is the frame around it, for its addresses.
    pub(super) fn llc(&mut self, p: Part<'_>, frame: Option<Part<'_>>) -> Done<bool> {
        self.proto = "llc";
        if p.len < 3 {
            return Err(Cut);
        }
        let (dsap, ssap) = (p.u8(0)?, p.u8(1)?);
        // Novell puts its packets into frames without LLC.
        if (dsap, ssap) == (0xff, 0xff) {
            return self.ipx(p, "IPX 802.3: ").map(|()| true);
        }
        let first = p.u8(2)?;
        let unnumbered = first & 3 == 3;
        let control = if unnumbered {
            u16::from(first)
        } else {
            p.array(2).map(u16::from_le_bytes)?
        };
        let size = if unnumbered { 3 } else { 4 };
        if self.opt.ether {
            say!(
                self,
                "LLC, dsap {} (0x{:02x}) ",
                sap(dsap & 0xfe),
                dsap & 0xfe
            );
            self.o.s(if dsap & 1 != 0 { "Group" } else { "Individual" });
            say!(self, ", ssap {} (0x{:02x}) ", sap(ssap & 0xfe), ssap & 0xfe);
            self.o.s(if ssap & 1 != 0 { "Response" } else { "Command" });
            if unnumbered {
                say!(self, ", ctrl 0x{control:02x}: ");
            } else {
                say!(self, ", ctrl 0x{control:04x}: ");
            }
        }
        let inner = p.skip(size);
        match (dsap, ssap, control) {
            (0xaa, 0xaa, 3) => {
                self.behind(5 + size);
                if !self.snap(inner)? {
                    if !self.opt.ether {
                        if let Some(frame) = frame {
                            self.mac(&frame.d[6..12]);
                            self.o.s(" > ");
                            self.mac(&frame.d[..6]);
                            self.o.c(b' ');
                        }
                        self.o.s("SNAP, ");
                        self.snap_kind(inner)?;
                    }
                    self.undecoded(p);
                    return Ok(false);
                }
                Ok(true)
            }
            (0x42, 0x42, 3) => {
                self.behind(size);
                self.stp(inner).map(|()| true)
            }
            (0xe0, 0xe0, 3) => {
                self.behind(size);
                self.ipx(inner, "IPX 802.2: ").map(|()| true)
            }
            (0x06, 0x06, 3) => {
                self.behind(size);
                self.ipv4(inner).map(|()| true)
            }
            // The number of the protocol follows, also where LLC says that it has none (RFC 1142, section 8.4).
            (0xfe, 0xfe, 3) => {
                self.behind(size);
                self.iso(inner).map(|()| true)
            }
            _ => Ok(self.llc_unknown(p, frame, dsap, ssap, control)),
        }
    }
    fn llc_unknown(
        &mut self,
        p: Part<'_>,
        frame: Option<Part<'_>>,
        dsap: u8,
        ssap: u8,
        control: u16,
    ) -> bool {
        if !self.opt.ether {
            let (from, to) = match frame {
                Some(frame) => (&frame.d[6..12], &frame.d[..6]),
                None => (&[][..], &[][..]),
            };
            self.mac(from);
            if dsap & 0xfe == ssap & 0xfe {
                self.o.s(" > ");
                self.mac(to);
                self.o.c(b' ');
                self.sap_name(dsap, "DSAP");
            } else {
                self.o.c(b' ');
                self.sap_name(ssap, "SSAP");
                self.o.s("> ");
                self.mac(to);
                self.o.c(b' ');
                self.sap_name(dsap, "DSAP");
            }
        }
        let answer = ssap & 1 != 0;
        let mut poll = control & 0x100 != 0;
        if control & 3 == 3 {
            poll = control & 0x10 != 0;
            let name = match control & 0xef {
                0x03 => "ui",
                0x0f => "dm",
                0x43 => "disc",
                0x63 => "ua",
                0x6f => "sabme",
                0x87 => "frmr",
                0xaf => "xid",
                0xe3 => "test",
                _ => "",
            };
            self.o.s("Unnumbered, ");
            if name.is_empty() {
                self.o.hex2((control & 0xef) as u8);
            } else {
                self.o.s(name);
            }
        } else if control & 1 == 0 {
            say!(
                self,
                "Information, send seq {}, rcv seq {}",
                control >> 1 & 127,
                control >> 9
            );
        } else {
            let name = ["Receiver Ready", "Receiver not Ready", "Reject", "?"]
                [usize::from(control >> 2 & 3)];
            say!(self, "Supervisory, {name}, rcv seq {}", control >> 9);
        }
        let flags = match (answer, poll) {
            (false, false) => "Command",
            (false, true) => "Poll",
            (true, false) => "Response",
            (true, true) => "Final",
        };
        say!(self, ", Flags [{flags}], length {}", p.len);
        self.undecoded(p);
        false
    }
    fn sap_name(&mut self, value: u8, which: &str) {
        match sap(value & 0xfe) {
            "Unknown" => say!(self, "Unknown {which} 0x{:02x} ", value & 0xfe),
            name => say!(self, "{name} "),
        }
    }

    /// The Subnetwork Access Protocol: an organization, and one of its protocols.
    fn snap(&mut self, p: Part<'_>) -> Done<bool> {
        self.proto = "snap";
        let (oui, pid) = (p.u24(0)?, p.u16(3)?);
        let inner = p.skip(5);
        if self.opt.ether {
            self.snap_kind(p)?;
        }
        match (oui, pid) {
            (0 | 0xf8, _) | (0x08_0007, 0x809b) => self.ethertype(pid, inner),
            (0xc, 0x010b | 0x010c) | (0x80c2, 0xe) => self.stp(inner).map(|()| true),
            (0xc, 0x0111) => self.udld(inner).map(|()| true),
            (0xc, 0x2000) => self.cdp(inner).map(|()| true),
            (0xc, 0x2004) => self.dtp(inner).map(|()| true),
            // Two bytes fill the header up in front of the frame (RFC 2427).
            (0x80c2, 1 | 7) => self.ethernet(inner.skip(2)).map(|_| true),
            _ => Ok(false),
        }
    }
    /// The organization and the protocol. The first is left out where all know it.
    fn snap_kind(&mut self, p: Part<'_>) -> Done {
        let (oui, pid) = (p.u24(0)?, p.u16(3)?);
        if self.opt.ether || oui != 0 {
            self.o.s("oui ");
            self.oui(oui);
            self.o.s(", ");
        }
        let (word, name) = match oui {
            0 => ("ethertype", name_of(ETHERTYPES, pid.into())),
            0xf8 | 0x08_0007 => ("pid", name_of(ETHERTYPES, pid.into())),
            0xc => ("pid", name_of(CISCO, pid.into())),
            0x80c2 => ("pid", name_of(BRIDGED, pid.into())),
            _ => ("pid", None),
        };
        say!(
            self,
            "{word} {} (0x{pid:04x}), length {}: ",
            name.unwrap_or("Unknown"),
            p.len.saturating_sub(5)
        );
        Ok(())
    }
    pub(super) fn oui(&mut self, oui: u32) {
        self.o.s(name_of(OUIS, oui).unwrap_or("Unknown"));
        say!(self, " (0x{oui:06x})");
    }

    /// Four bytes with the address family, in the byte order of the machine that captured.
    fn loopback_family(&mut self, p: Part<'_>, link: u16) -> Done<usize> {
        self.proto = if link == NULL { "null" } else { "loop" };
        if p.len < 4 {
            return Err(Cut);
        }
        let mut family = p.u32(0)?;
        if family & 0xffff_0000 != 0 {
            family = family.swap_bytes();
        }
        let rest = p.skip(4);
        self.header = Some(4);
        let name = match family {
            2 => "IPv4",
            6 => "NS",
            7 => "ISO",
            16 => "Appletalk",
            23 => "IPX",
            24 | 28 | 30 => "IPv6",
            _ => "Unknown",
        };
        let decoded = matches!(family, 2 | 7 | 24 | 28 | 30);
        if self.opt.ether || !decoded {
            if self.opt.quiet {
                say!(
                    self,
                    "AF {}, length {}: ",
                    if name == "Unknown" {
                        format!("{name} ({family})")
                    } else {
                        name.into()
                    },
                    p.len
                );
            } else {
                say!(self, "AF {name} ({family}), length {}: ", p.len);
            }
        }
        match family {
            2 => self.ipv4(rest)?,
            24 | 28 | 30 => self.ipv6(rest)?,
            7 => self.iso(rest)?,
            _ => self.undecoded(rest),
        }
        Ok(4)
    }

    /// What Linux makes of a frame when it captures on every interface.
    fn cooked(&mut self, p: Part<'_>) -> Done<usize> {
        self.proto = "sll";
        if p.len < 16 {
            return Err(Cut);
        }
        p.need(16)?;
        let head = Cooked {
            kind: p.u16(14)?,
            arrival: p.size(0)?,
            hardware: p.u16(2)?,
            address: p.get(6, 6)?,
            has_address: p.u16(4)? == 6,
            interface: None,
            length: p.len,
        };
        if self.opt.ether {
            self.cooked_header(&head, head.kind);
        }
        self.cooked_payload(&head, p, 16)
    }
    /// The second form names the interface too.
    fn cooked2(&mut self, p: Part<'_>) -> Done<usize> {
        self.proto = "sll2";
        if p.len < 20 {
            return Err(Cut);
        }
        p.need(20)?;
        let index = p.u32(4)?;
        let head = Cooked {
            kind: p.u16(0)?,
            arrival: p.size(10)? >> 8,
            hardware: p.u16(8)?,
            address: p.get(12, 6)?,
            has_address: p.u8(11)? == 6,
            interface: Some(index),
            length: p.len,
        };
        if !self.lookup.interfaces.contains_key(&index) {
            let name = crate::host::interface_name(index).unwrap_or_else(|| b"?".to_vec());
            self.lookup.interfaces.insert(index, name);
        }
        let name = &self.lookup.interfaces[&index];
        self.o.b(name);
        self.o.b(&b"     "[name.len().min(5)..]);
        self.o.s([" In  ", " B   ", " M   ", " P   ", " Out "]
            .get(head.arrival)
            .unwrap_or(&" ?   "));
        if self.opt.ether {
            self.cooked_header(&head, head.kind);
        }
        self.cooked_payload(&head, p, 20)
    }
    fn cooked_header(&mut self, head: &Cooked<'_>, kind: u16) {
        match head.interface {
            Some(index) => say!(self, "ifindex {index} "),
            None => self.o.s([" In ", "  B ", "  M ", "  P ", "Out "]
                .get(head.arrival)
                .unwrap_or(&"  ? ")),
        }
        if head.has_address {
            self.mac(head.address);
            self.o.c(b' ');
        }
        match kind {
            1 => self.o.s("802.3, "),
            4 => self.o.s("802.2, "),
            _ => self.kind_of(kind),
        }
        say!(self, "length {}: ", head.length);
    }
    fn cooked_payload(&mut self, head: &Cooked<'_>, whole: Part<'_>, mut at: usize) -> Done<usize> {
        let mut kind = head.kind;
        loop {
            let p = whole.skip(at);
            self.header = Some(at.min(whole.d.len()));
            match kind {
                4 if !NOT_ETHERNET.contains(&head.hardware) => {
                    let decoded = self.llc(p, None)?;
                    return Ok(self.header.filter(|_| decoded).unwrap_or(at));
                }
                0x8100 | 0x88a8 | 0x9100 | 0x9200 => {
                    self.proto = "vlan";
                    if p.len < 4 {
                        return Err(Cut);
                    }
                    let tag = p.u16(0)?;
                    kind = p.u16(2)?;
                    at += 4;
                    if self.opt.ether {
                        self.vlan_tag(tag);
                    }
                    say!(
                        self,
                        "ethertype {}, ",
                        name_of(ETHERTYPES, kind.into()).unwrap_or("Unknown")
                    );
                    continue;
                }
                0..=1500 => self.undecoded(p),
                _ if !self.ethertype(kind, p)? => {
                    if !self.opt.ether {
                        self.cooked_header(head, kind);
                    }
                    self.undecoded(p);
                }
                _ => {}
            }
            return Ok(at);
        }
    }
}

struct Cooked<'a> {
    kind: u16,
    arrival: usize,
    hardware: u16,
    address: &'a [u8],
    has_address: bool,
    interface: Option<u32>,
    length: usize,
}
/// Hardware types whose frames have other protocol numbers than Ethernet's.
const NOT_ETHERNET: [u16; 1] = [824];

fn sap(value: u8) -> &'static str {
    match value {
        0x00 => "Null",
        0x02 => "802.1B I",
        0x04 => "SNA",
        0x06 => "IP",
        0x0e => "ProWay NM",
        0x42 => "STP",
        0x4e => "RS511",
        0x7e => "ISO8208",
        0x8e => "ProWay",
        0xaa => "SNAP",
        0xe0 => "IPX",
        0xf0 => "NetBeui",
        0xfe => "OSI",
        _ => "Unknown",
    }
}
/// Organizations that a frame can name.
pub(super) const OUIS: &[(u32, &str)] = &[
    (0, "Ethernet"),
    (0x00000c, "Cisco"),
    (0x0000f8, "Cisco bridged"),
    (0x0080c2, "Ethernet bridged"),
    (0x080007, "Appletalk"),
    (0x00120f, "IEEE 802.3 Private"),
    (0x0012bb, "ANSI/TIA"),
    (0x001b21, "DCBX"),
];
const CISCO: &[(u32, &str)] = &[
    (0x010b, "PVST"),
    (0x010c, "VLAN Bridge"),
    (0x0111, "UDLD"),
    (0x2000, "CDP"),
    (0x2003, "VTP"),
    (0x2004, "DTP"),
];
const BRIDGED: &[(u32, &str)] = &[
    (1, "Ethernet + FCS"),
    (7, "Ethernet w/o FCS"),
    (2, "802.4 + FCS"),
    (8, "802.4 w/o FCS"),
    (3, "Token Ring + FCS"),
    (9, "Token Ring w/o FCS"),
    (4, "FDDI + FCS"),
    (0xa, "FDDI w/o FCS"),
    (5, "802.6 + FCS"),
    (0xb, "802.6 w/o FCS"),
    (0xe, "BPDU"),
];
