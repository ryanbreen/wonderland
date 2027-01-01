//! Link types with a header of their own around what others carry: PPP and Cisco's HDLC on serial lines, the logs of pf(4)
//! and of Linux's netfilter, Per-Packet Information, the headers of wireless cards, and what Linux says of USB. Most
//! of them are described in pcap-linktype(7) and at the pages that it names.
use super::{names::ETHERTYPES, tunnel::PPP, *};
use crate::links;

const LE: fn([u8; 2]) -> u16 = u16::from_le_bytes;

const PF_REASONS: &[(u32, &str)] = &[
    (0, "0(match)"),
    (1, "1(bad-offset)"),
    (2, "2(fragment)"),
    (3, "3(short)"),
    (4, "4(normalize)"),
    (5, "5(memory)"),
    (6, "6(bad-timestamp)"),
    (7, "7(congestion)"),
    (8, "8(ip-option)"),
    (9, "9(proto-cksum)"),
    (10, "10(state-mismatch)"),
    (11, "11(state-insert)"),
    (12, "12(state-limit)"),
    (13, "13(src-limit)"),
    (14, "14(synproxy)"),
];
const PF_ACTIONS: &[(u32, &str)] = &[
    (0, "pass"),
    (1, "block"),
    (2, "scrub"),
    (4, "nat"),
    (5, "nonat"),
    (6, "binat"),
    (7, "nobinat"),
    (8, "rdr"),
    (9, "nordr"),
    (10, "synproxy-drop"),
];

impl Show {
    /// PPP as RFC 1662 puts it on a serial line, without its flags.
    pub(super) fn ppp_serial(&mut self, whole: Part<'_>) -> Done<usize> {
        self.proto = "ppp_hdlc";
        whole.need(2)?;
        let first = whole.array(0)?;
        if matches!(first, [0x0f | 0x8f, _]) {
            return self.cisco(whole);
        }
        // Both fields can be left out, and a protocol with an odd first byte is that byte alone.
        let start = if first == [0xff, 3] { 2 } else { 0 };
        let (protocol, at) = match whole.u8(start)? {
            odd if odd & 1 == 1 => (odd.into(), start + 1),
            _ => (whole.u16(start)?, start + 2),
        };
        if self.opt.ether {
            say!(self, "{:02x} {:02x} {} ", first[0], first[1], whole.len);
        }
        let p = whole.skip(at);
        self.named(PPP, protocol, "unknown PPP protocol (0x%x)");
        self.o.s(": ");
        match protocol {
            0x0021 => self.ip_any(p)?,
            0x0057 => self.ip_any(p)?,
            _ => self.ppp_body(protocol, p)?,
        }
        Ok(0)
    }

    /// Cisco's way to put packets on a serial line (RFC 1547, section 4.3.1, names its parts).
    pub(super) fn cisco(&mut self, whole: Part<'_>) -> Done<usize> {
        self.proto = "chdlc";
        whole.need(4)?;
        let kind = whole.u16(2)?;
        let told = self.opt.ether;
        if told {
            match whole.u8(0)? {
                0x0f => self.o.s("unicast"),
                0x8f => self.o.s("bcast"),
                other => say!(self, "0x{other:02x}"),
            }
            self.o.s(", ethertype ");
            self.named(ETHERTYPES, kind, "Unknown");
            say!(self, " (0x{kind:04x}), length {}: ", whole.len);
        }
        let p = whole.skip(4);
        match kind {
            0x0800 => self.ipv4(p)?,
            0x86dd => self.ipv6(p)?,
            0x8035 => self.slarp(p)?,
            0x8847 | 0x8848 => self.mpls(p)?,
            0x0023 | 0xfefe => {
                // A byte that LLC would have can stand in front.
                let pad = usize::from(matches!(p.u8(0)?, 0 | 3));
                self.iso(p.skip(pad))?;
            }
            _ if told => {}
            _ => say!(self, "unknown CHDLC protocol (0x{kind:04x})"),
        }
        Ok(4)
    }
    /// How both ends of a line learn their addresses, and that the other one is there.
    fn slarp(&mut self, p: Part<'_>) -> Done {
        say!(self, "SLARP (length: {}), ", p.len);
        p.need(14)?;
        match p.u32(0)? {
            0 => self.o.s("request"),
            1 => {
                self.o.s("reply ");
                self.ip4(p.array(4)?);
                self.o.c(b'/');
                self.ip4(p.array(8)?);
            }
            2 => {
                say!(self, "keepalive: mineseen=0x{:08x}", p.u32(4)?);
                say!(self, ", yourseen=0x{:08x}, reliability=0x{:04x}", p.u32(8)?, p.u16(12)?);
                if p.len >= 18 {
                    let up = p.u32(14)? / 1000;
                    say!(self, ", link uptime={}d{}h", up / 86400, up / 3600 % 24);
                    say!(self, "{}m{}s", up / 60 % 60, up % 60);
                }
            }
            code => say!(self, "0x{code:02x} unknown"),
        }
        Ok(())
    }

    /// What pf(4) logs. The header's numbers are in network order.
    pub(super) fn pflog(&mut self, p: Part<'_>) -> Done<usize> {
        self.proto = "pflog";
        let size = usize::from(p.u8(0)?);
        if size < 61 {
            self.o.s("[pflog: invalid header length!]");
            return Ok(size.next_multiple_of(4));
        }
        let size = size.next_multiple_of(4);
        p.need(size)?;
        let family = p.u8(1)?;
        let known = matches!(family, 2 | 24 | 28 | 30);
        if self.opt.ether || !known {
            say!(self, "rule {}", p.u32(36)?);
            // A rule of an anchor has the number of that, its name, and a number in there.
            let inner = p.u32(40)?;
            if inner != u32::MAX {
                self.o.c(b'.');
                self.word(p.get(20, 16)?);
                say!(self, ".{inner}");
            }
            self.o.c(b'/');
            self.named(PF_REASONS, p.u8(3)?, "unkn(%)");
            self.o.s(": ");
            self.named(PF_ACTIONS, p.u8(2)?, "unkn(%)");
            self.o.c(b' ');
            self.named(&[(0, "in/out"), (1, "in"), (2, "out")], p.u8(60)?, "unkn(%)");
            self.o.s(" on ");
            self.word(p.get(4, 16)?);
            self.o.s(": ");
        }
        let packet = p.skip(size);
        match family {
            2 => self.ipv4(packet)?,
            24 | 28 | 30 => self.ipv6(packet)?,
            _ => self.undecoded(packet),
        }
        Ok(size)
    }

    /// A packet that a rule of netfilter handed on, among other fields, each with its length and its kind.
    pub(super) fn nflog(&mut self, p: Part<'_>) -> Done<usize> {
        self.proto = "nflog";
        p.need(4)?;
        let (family, version) = (p.u8(0)?, p.u8(1)?);
        if version != 0 {
            say!(self, "version {version} (unknown)");
            return Ok(p.len);
        }
        if self.opt.ether {
            self.nflog_head(family, p, p.len);
        }
        let mut at = 4;
        let mut packet = p.skip(p.len);
        while at < p.len {
            let [size, kind] = [LE(p.array(at)?), LE(p.array(at + 2)?)];
            // The highest two bits say how the field is written.
            let (size, kind) = (usize::from(size), kind & 0x3fff);
            if size < 4 || size > p.len - at {
                return Err(Cut);
            }
            if kind == 9 {
                packet = p.skip(at + 4);
                at += 4;
                break;
            }
            at += size.next_multiple_of(4);
        }
        match family {
            2 => self.ipv4(packet)?,
            10 => self.ipv6(packet)?,
            _ => {
                if !self.opt.ether {
                    self.nflog_head(family, p, p.len - 4);
                }
                self.undecoded(packet);
            }
        }
        Ok(at.min(p.len))
    }
    fn nflog_head(&mut self, family: u8, p: Part<'_>, size: usize) {
        say!(self, "version 0, resource ID {}, ", p.u16(2).unwrap_or(0));
        self.o.s(if self.opt.quiet { "" } else { "family " });
        let name = name_of(&[(2, "IPv4"), (10, "IPv6")], family.into());
        self.o.s(name.unwrap_or("Unknown"));
        match (self.opt.quiet, name) {
            (true, None) => say!(self, " NFLOG (0x{family:02x})"),
            (true, _) => {}
            (false, _) => say!(self, " ({family})"),
        }
        say!(self, ", length {size}: ");
    }

    /// A header with fields about a packet of any other link type.
    pub(super) fn ppi(&mut self, p: Part<'_>) -> Done<usize> {
        self.proto = "ppi";
        p.need(8)?;
        let size = usize::from(LE(p.array(2)?));
        if !(8..=65532).contains(&size) {
            say!(self, " [length {size} < 8 or > 65532]");
            self.invalid()?;
            return Ok(p.len);
        }
        p.need(size)?;
        let number = u32::from_le_bytes(p.array(4)?);
        let inner = u16::try_from(number).map_or(u16::MAX, links::canonical);
        let known = link::known(inner);
        if self.opt.ether || !known {
            let name = links::name(inner).map_or("UNKNOWN", |(name, _)| name);
            if self.opt.quiet {
                self.o.s(name);
            } else {
                say!(self, "V.{} DLT {name} ({number}) len {size}", p.u8(0)?);
            }
            say!(self, ", length {}: ", p.len);
        }
        let rest = p.skip(size);
        if !known {
            self.undecoded(rest);
            return Ok(size);
        }
        self.deeper(|show| show.link(inner, rest)).map(|more| size + more)
    }

    /// What the drivers of some wireless cards put in front of a frame: the header of a Prism card, or one of AVS,
    /// which says how long it is.
    pub(super) fn prism(&mut self, p: Part<'_>) -> Done<usize> {
        self.proto = "prism";
        p.need(8)?;
        let size = match p.u32(0)? {
            0x8021_1001 | 0x8021_1002 => p.u32(4)? as usize,
            _ => 144,
        };
        p.need(size)?;
        self.wifi(p.skip(size), false).map(|n| (size + n).min(p.d.len()))
    }

    /// What happens on a bus of USB (Linux's Documentation/usb/usbmon.rst), in the byte order of this machine.
    pub(super) fn usb(&mut self, p: Part<'_>, size: usize) -> Done<usize> {
        self.proto = if size == 48 { "usb_linux_48_byte" } else { "usb_linux_64_byte" };
        p.need(size)?;
        if self.opt.quiet {
            self.o.s("USB");
            return Ok(size);
        }
        let (event, kind) = (p.u8(8)?, p.u8(9)?);
        let kind = ["ISOCHRONOUS", "INTERRUPT", "CONTROL", "BULK"].get(usize::from(kind));
        self.o.s("USB ");
        self.o.s(kind.unwrap_or(&" ?"));
        self.o.s(match event {
            b'S' => " SUBMIT",
            b'C' => " COMPLETE",
            b'E' => " ERROR",
            _ => " ?",
        });
        // The answer comes the other way, and an interrupt is asked of the device.
        self.o.s(match (kind, event == b'S') {
            (None, _) => "",
            (Some(&"INTERRUPT"), true) => " from",
            (Some(&"INTERRUPT"), false) => " to",
            (_, true) => " to",
            (_, false) => " from",
        });
        let bus = u16::from_ne_bytes(p.array(12)?);
        say!(self, " {bus}:{}:{}", p.u8(11)?, p.u8(10)? & 127);
        Ok(size)
    }
}
