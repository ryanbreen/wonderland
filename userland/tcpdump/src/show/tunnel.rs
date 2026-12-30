//! Packets inside of other packets: GRE (RFC 2784, RFC 2890, and RFC 2637), VXLAN (RFC 7348),
//! ESP in UDP (RFC 3948), and PPP with what sets it up (RFC 1661, RFC 2516, and IEEE 802.1X).
use super::*;

const GRE_FLAGS: &[(u32, &str)] = &[
    (0x8000, "checksum present"),
    (0x4000, "routing present"),
    (0x2000, "key present"),
    (0x1000, "sequence# present"),
    (0x0800, "source routing present"),
    (0x0080, "ack present"),
];

impl Show {
    pub(super) fn gre(&mut self, p: Part<'_>) -> Done {
        self.proto = "gre";
        let flags = p.u16(0)?;
        let version = flags & 7;
        say!(self, "GREv{version}");
        if version > 1 {
            self.o.s(" ERROR: unknown-version");
            return Ok(());
        }
        let has = |bit: u16| flags & bit != 0;
        let verbose = self.opt.verbose > 0;
        if verbose {
            self.o.s(", Flags ");
            self.flags(flags.into(), GRE_FLAGS);
        }
        let protocol = p.u16(2)?;
        let mut at = 4;
        if version == 0 {
            if has(0xc000) {
                let sum = p.u16(at)?;
                if verbose {
                    say!(self, ", sum 0x{sum:x}");
                }
                say!(self, ", off 0x{:x}", p.u16(at + 2)?);
                at += 4;
            }
            if has(0x2000) {
                say!(self, ", key=0x{:x}", p.u32(at)?);
                at += 4;
            }
        } else if has(0x2000) {
            p.need(at + 4)?;
            say!(self, ", call {}", p.u16(at + 2)?);
            at += 4;
        }
        if has(0x1000) {
            say!(self, ", seq {}", p.u32(at)?);
            at += 4;
        }
        if version == 1 && has(0x80) {
            say!(self, ", ack {}", p.u32(at)?);
            at += 4;
        }
        if version == 0 && has(0x4000) {
            loop {
                let (family, size) = (p.u16(at)?, usize::from(p.u8(at + 3)?));
                at += 4;
                if family == 0 && size == 0 {
                    break;
                }
                say!(self, ", (rtaf=0x{family:x})");
                p.need(at + size)?;
                at += size;
            }
        }
        if version == 1 && !has(0x1000) {
            say!(self, ", no-payload, length {}", p.len);
            return Ok(());
        }
        if self.opt.ether {
            let name = name_of(names::ETHERTYPES, protocol.into()).unwrap_or("unknown");
            say!(self, ", proto {name} (0x{protocol:04x})");
        }
        say!(self, ", length {}", p.len);
        self.o.s(if verbose { "\n\t" } else { ": " });
        let inner = p.skip(at);
        if version == 1 && protocol == 0x880b {
            return self.ppp(inner);
        }
        match protocol {
            0x0800 => self.ipv4(inner),
            0x86dd => self.ipv6(inner),
            0x8847 => self.mpls(inner),
            0x6558 => self.ethernet(inner).map(|_| ()),
            _ => {
                say!(self, "gre-proto-0x{protocol:x}");
                Ok(())
            }
        }
    }

    /// VXLAN, and what Cisco made of the same header.
    pub(super) fn vxlan(&mut self, p: Part<'_>, name: &'static str) -> Done {
        self.proto = if name == "OTV" { "otv" } else { "vxlan" };
        self.o.s(name);
        if p.len < 8 {
            return self.invalid();
        }
        let flags = p.u8(0)?;
        self.o.s(", flags [");
        self.o.c(if flags & 8 != 0 { b'I' } else { b'.' });
        if flags & 8 == 0 {
            self.o.0.pop();
            self.o.s("invalid");
        }
        say!(self, "] (0x{flags:02x}), ");
        if name == "OTV" {
            say!(self, "overlay {}, instance {}\n", p.u24(1)?, p.u24(4)?);
        } else {
            say!(self, "vni {}\n", p.u24(4)?);
        }
        self.ethernet(p.skip(8)).map(|_| ())
    }

    /// What port 4500 carries through a translator of addresses.
    pub(super) fn esp_in_udp(&mut self, p: Part<'_>, h: &ip::Hosts) -> Done {
        self.proto = "isakmp";
        if p.u8(0)? == 0xff && p.len == 1 {
            self.o.s("isakmp-nat-keep-alive");
            return Ok(());
        }
        if p.u32(0)? == 0 {
            self.o.s("NONESP-encap: isakmp");
            return Ok(());
        }
        self.o.s("UDP-encap: ");
        self.esp(p, h, 0)
    }

    /// PPP over Ethernet, in its discovery and then in its session.
    pub(super) fn pppoe(&mut self, p: Part<'_>) -> Done {
        const CODES: &[(u32, &str)] = &[
            (9, "PADI"),
            (7, "PADO"),
            (0x19, "PADR"),
            (0x65, "PADS"),
            (0xa7, "PADT"),
            (0, ""),
        ];
        const TAGS: &[(u32, &str)] = &[
            (0, "EOL"),
            (0x101, "Service-Name"),
            (0x102, "AC-Name"),
            (0x103, "Host-Uniq"),
            (0x104, "AC-Cookie"),
            (0x105, "Vendor-Specific"),
            (0x110, "Relay-Session-ID"),
            (0x120, "PPP-Max-Payload"),
            (0x201, "Service-Name-Error"),
            (0x202, "AC-System-Error"),
            (0x203, "Generic-Error"),
        ];
        self.proto = "pppoe";
        if p.len < 6 {
            say!(self, " (length {} < 6)", p.len);
            return self.invalid();
        }
        p.need(6)?;
        let (first, code, session, size) = (p.u8(0)?, p.u8(1)?, p.u16(2)?, p.size(4)?);
        if first >> 4 != 1 {
            say!(self, " [ver {}]", first >> 4);
        }
        if first & 15 != 1 {
            say!(self, " [type {}]", first & 15);
        }
        self.o.s("PPPoE ");
        match name_of(CODES, code.into()) {
            Some(name) => self.o.s(name),
            None => say!(self, "PAD-{code:X}"),
        }
        let rest = p.skip(6);
        if size > rest.len {
            say!(self, " [len {size} > {}!]", rest.len);
        }
        if session != 0 {
            say!(self, " [ses 0x{session:x}]");
        }
        if code == 0 {
            self.o.c(b' ');
            return self.ppp(rest.limit(size));
        }
        let rest = Part {
            len: size,
            ..rest.limit(size)
        };
        let mut at = 0;
        while at < rest.len {
            let (kind, size) = (rest.u16(at)?, rest.size(at + 2)?);
            let value = rest.slice(at + 4, size);
            value.need(value.len)?;
            let value = value.d;
            at += 4 + size;
            self.o.s(" [");
            match name_of(TAGS, kind.into()) {
                Some(name) => self.o.s(name),
                None => say!(self, "TAG-0x{kind:x}"),
            }
            if size > 0 {
                // Text if most of it is, and a number otherwise.
                self.o.s(" \"");
                for &byte in value.iter().take(79) {
                    self.o.c(if (b' '..=b'~').contains(&byte) {
                        byte
                    } else {
                        b'.'
                    });
                }
                self.o.c(b'"');
            }
            self.o.c(b']');
            if kind == 0 {
                break;
            }
        }
        Ok(())
    }

    /// A PPP packet from its protocol on.
    pub(super) fn ppp(&mut self, p: Part<'_>) -> Done {
        self.ppp_frame(p).map(|_| ())
    }
    /// The same with the address and the control field in front, where they are there.
    pub(super) fn ppp_frame(&mut self, whole: Part<'_>) -> Done<usize> {
        self.proto = "ppp";
        if whole.len < 2 {
            return Err(Cut);
        }
        let mut at = 0;
        if whole.u16(0)? == 0xff03 {
            at = 2;
            if whole.len < 4 {
                return Err(Cut);
            }
        }
        // A protocol with an odd first byte is that byte alone (RFC 1661, 6.5).
        let protocol = match whole.u8(at)? {
            odd if odd & 1 == 1 => {
                at += 1;
                odd.into()
            }
            _ => {
                at += 2;
                whole.u16(at - 2)?
            }
        };
        if self.opt.ether {
            self.named(PPP, protocol, "unknown");
            say!(self, " (0x{protocol:04x}), length {}: ", whole.len);
        }
        let p = whole.skip(at);
        match protocol {
            0x0021 | 0x002f => self.ipv4(p)?,
            0x0057 => self.ipv6(p)?,
            0x0281 | 0x0283 => self.mpls(p)?,
            0xc023 => self.ppp_password(p)?,
            0xc223 => self.ppp_challenge(p)?,
            0x8021 | 0x8023 | 0x8057 | 0x80fd | 0x8281 | 0xc021 | 0xc02b => {
                self.ppp_control(protocol, p)?
            }
            _ => {
                match name_of(PPP, protocol.into()) {
                    Some(name) => say!(self, "{name} "),
                    None if self.opt.ether => {
                        self.o.0.truncate(self.o.0.len() - 2);
                    }
                    None => say!(self, "unknown PPP protocol (0x{protocol:04x}) "),
                }
                self.dump_under("\n\t", p, usize::MAX);
            }
        }
        Ok(0)
    }
    /// The head of what the two ends settle. The options are shown as bytes.
    fn ppp_control(&mut self, protocol: u16, p: Part<'_>) -> Done {
        const CODES: [&str; 16] = [
            "Vendor-Extension",
            "Conf-Request",
            "Conf-Ack",
            "Conf-Nack",
            "Conf-Reject",
            "Term-Request",
            "Term-Ack",
            "Code-Reject",
            "Prot-Reject",
            "Echo-Request",
            "Echo-Reply",
            "Disc-Req",
            "Ident",
            "Time-Remaining",
            "Reset-Req",
            "Reset-Ack",
        ];
        self.named(PPP, protocol, "");
        let (code, id) = (p.u8(0)?, p.u8(1)?);
        match CODES.get(usize::from(code)) {
            Some(name) => say!(self, ", {name}"),
            None => self.o.s(", Unknown Opcode"),
        }
        say!(self, " (0x{code:02x}), id {id}, length {}", p.len + 2);
        if self.opt.verbose == 0 {
            return Ok(());
        }
        let size = p.size(2)?;
        say!(self, "\n\tencoded length {size}");
        if size > 4 {
            self.dump_under("\n\t  ", p.skip(4), size - 4);
        }
        Ok(())
    }
    fn ppp_password(&mut self, p: Part<'_>) -> Done {
        self.o.s("PAP, ");
        let (code, id) = (p.u8(0)?, p.u8(1)?);
        self.named(
            &[(1, "Auth-Req"), (2, "Auth-ACK"), (3, "Auth-NACK")],
            code,
            "unknown",
        );
        say!(self, " (0x{code:02x}), id {id}");
        let size = p.size(2)?;
        if size > p.len {
            say!(self, ", length {size} > packet size");
            return Ok(());
        }
        let p = p.limit(size);
        match code {
            1 => {
                let mut at = 4;
                for name in [", Peer ", ", Name "] {
                    if at >= p.len {
                        break;
                    }
                    let size = usize::from(p.u8(at)?);
                    self.o.s(name);
                    self.o.text(p.get(at + 1, size)?);
                    at += 1 + size;
                }
            }
            2 | 3 if p.len > 4 => {
                let size = usize::from(p.u8(4)?);
                self.o.s(", Msg ");
                self.o.text(p.get(5, size)?);
            }
            _ => {}
        }
        Ok(())
    }
    fn ppp_challenge(&mut self, p: Part<'_>) -> Done {
        if p.len < 1 {
            return Err(Cut);
        }
        self.o.s("CHAP, ");
        let (code, id) = (p.u8(0)?, p.u8(1)?);
        self.named(
            &[
                (1, "Challenge"),
                (2, "Response"),
                (3, "Success"),
                (4, "Fail"),
            ],
            code,
            "unknown",
        );
        say!(self, " (0x{code:02x}), id {id}");
        let size = p.size(2)?;
        let p = p.limit(size);
        match code {
            1 | 2 if p.len > 4 => {
                let size = usize::from(p.u8(4)?);
                self.o.s(if code == 1 { ", Value " } else { ", Value " });
                self.o.hexes(p.get(5, size)?);
                self.o.s(", Name ");
                self.o.text(p.skip(5 + size).d);
            }
            3 | 4 => {
                self.o.s(", Msg ");
                self.o.text(p.skip(4).d);
            }
            _ => {}
        }
        Ok(())
    }

    /// The Extensible Authentication Protocol in Ethernet (IEEE 802.1X).
    pub(super) fn eapol(&mut self, p: Part<'_>) -> Done {
        self.proto = "eap";
        let (version, kind, size) = (p.u8(0)?, p.u8(1)?, p.size(2)?);
        let kinds = [
            (0, "EAP packet"),
            (1, "EAPOL start"),
            (2, "EAPOL logoff"),
            (3, "EAPOL key"),
            (4, "Encapsulated ASF alert"),
        ];
        self.named(&kinds, kind, "unknown");
        say!(self, " ({kind}) v{version}, len {size}");
        if self.opt.verbose == 0 || kind != 0 {
            return Ok(());
        }
        let p = p.skip(4);
        if p.len == 0 {
            return Err(Cut);
        }
        self.o.s(", ");
        self.eap(p)
    }
    pub(super) fn eap(&mut self, p: Part<'_>) -> Done {
        self.proto = "eap";
        let codes = [
            (1, "Request"),
            (2, "Response"),
            (3, "Success"),
            (4, "Failure"),
        ];
        let (code, size) = (p.u8(0)?, p.size(2)?);
        if size != p.len {
            self.o.s("EAP fragment?");
            return Ok(());
        }
        self.named(&codes, code, "unknown");
        say!(self, " ({code}), id {}, len {size}", p.u8(1)?);
        if code != 1 && code != 2 {
            return Ok(());
        }
        if size < 5 {
            self.o.s(" (too short for EAP request/response)");
            return Ok(());
        }
        let kind = p.u8(4)?;
        self.o.s("\n\t\t Type ");
        self.named(EAP, kind, "unknown");
        say!(self, " ({kind})");
        let value = p.skip(5);
        match kind {
            1 | 2 if value.len > 0 => {
                self.o.s(if kind == 1 {
                    ", Identity: "
                } else {
                    ", Notification: "
                });
                self.o.text(value.d);
            }
            3 if value.len > 0 => {
                for (i, &method) in value.d.iter().enumerate() {
                    self.o.s(if i > 0 { ", " } else { " " });
                    self.named(EAP, method, "unknown");
                    say!(self, " ({method})");
                }
            }
            13 | 21 | 43 => {
                let flags = value.u8(0)?;
                match kind {
                    21 => say!(self, " TTLSv{}", flags & 7),
                    43 => say!(self, " FASTv{}", flags & 7),
                    _ => {}
                }
                self.o.s(" flags ");
                self.flags(
                    flags.into(),
                    &[
                        (0x80, "L bit"),
                        (0x40, "More fragments bit"),
                        (0x20, "Start bit"),
                    ],
                );
                say!(self, " 0x{flags:02x}");
                if flags & 0x80 != 0 {
                    say!(self, ", len {}", value.u32(1)?);
                }
            }
            _ => {}
        }
        Ok(())
    }
}

const EAP: &[(u32, &str)] = &[
    (0, "No proposed"),
    (1, "Identity"),
    (2, "Notification"),
    (3, "Nak"),
    (4, "MD5-challenge"),
    (5, "OTP"),
    (6, "GTC"),
    (13, "TLS"),
    (18, "SIM"),
    (21, "TTLS"),
    (23, "AKA"),
    (43, "FAST"),
    (254, "Expanded types"),
    (255, "Experimental"),
];
/// Protocols in PPP.
const PPP: &[(u32, &str)] = &[
    (0x0021, "IP"),
    (0x0023, "OSI"),
    (0x0025, "NS"),
    (0x0027, "DECNET"),
    (0x0029, "APPLE"),
    (0x002b, "IPX"),
    (0x002d, "VJC IP"),
    (0x002f, "VJNC IP"),
    (0x0031, "BRPDU"),
    (0x0033, "STII"),
    (0x0035, "VINES"),
    (0x003d, "MLPPP"),
    (0x0057, "IP6"),
    (0x00fd, "Compressed"),
    (0x0201, "HELLO"),
    (0x0231, "LUXCOM"),
    (0x0233, "SNS"),
    (0x0281, "MPLS"),
    (0x0283, "MPLS"),
    (0x8021, "IPCP"),
    (0x8023, "OSICP"),
    (0x8025, "NSCP"),
    (0x8027, "DECNETCP"),
    (0x8029, "APPLECP"),
    (0x802b, "IPXCP"),
    (0x8033, "STIICP"),
    (0x8035, "VINESCP"),
    (0x8057, "IP6CP"),
    (0x80fd, "CCP"),
    (0x8281, "MPLSCP"),
    (0xc021, "LCP"),
    (0xc023, "PAP"),
    (0xc025, "LQM"),
    (0xc027, "SPAP"),
    (0xc02b, "BACP"),
    (0xc02d, "BAP"),
    (0xc03d, "MLPPP-CP"),
    (0xc223, "CHAP"),
    (0xc227, "EAP"),
];
