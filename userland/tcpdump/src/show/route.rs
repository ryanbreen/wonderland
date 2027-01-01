//! How routers tell each other of routes and of who stands in for whom: RIP (RFC 1058 and RFC
//! 2453), RIPng (RFC 2080), HSRP (RFC 2281), and VRRP (RFC 3768 and RFC 9568).
use super::{ip::Hosts, *};

const RIP: &[(u32, &str)] = &[
    (1, "Request"),
    (2, "Response"),
    (3, "Trace on"),
    (4, "Trace off"),
    (6, "Triggered Request"),
    (7, "Triggered Response"),
    (8, "Triggered Acknowledgement"),
    (9, "Update Request"),
    (10, "Update Response"),
    (11, "Update Acknowledge"),
];
const FAMILIES: &[(u32, &str)] = &[
    (2, "IPv4"),
    (6, "NS"),
    (7, "ISO"),
    (16, "Appletalk"),
    (23, "IPX"),
    (24, "IPv6"),
    (28, "IPv6"),
    (30, "IPv6"),
];
const HSRP: &[(u32, &str)] = &[(0, "hello"), (1, "coup"), (2, "resign")];
const STANDBY: &[(u32, &str)] = &[
    (0, "initial"),
    (1, "learn"),
    (2, "listen"),
    (4, "speak"),
    (8, "standby"),
    (16, "active"),
];

impl Show {
    pub(super) fn rip(&mut self, p: Part<'_>) -> Done {
        self.proto = "rip";
        if p.len < 4 {
            return Err(Cut);
        }
        p.need(4)?;
        let (command, version) = (p.u8(0)?, p.u8(1)?);
        if self.opt.verbose > 0 {
            self.o.s("\n\t");
        }
        say!(self, "RIPv{version}, ");
        self.named(RIP, command, "unknown command (%)");
        say!(self, ", length: {}", p.len);
        if self.opt.verbose == 0 {
            return Ok(());
        }
        match (command, version) {
            (1 | 2, 1) => {
                let mut rest = p.skip(4);
                say!(self, ", routes: {}", p.len / 20);
                while rest.len > 0 {
                    self.rip_first(rest)?;
                    if rest.len < 20 {
                        return Err(Cut);
                    }
                    rest = rest.skip(20);
                }
            }
            (1 | 2, 2) => {
                let mut rest = p.skip(4);
                say!(self, ", routes: {} or less", p.len / 20);
                let mut first = true;
                while rest.len > 0 {
                    if !self.rip_second(rest, first)? {
                        break;
                    }
                    first = false;
                    if rest.len < 20 {
                        say!(self, " [remaining entries length {} < 20]", rest.len);
                        self.invalid()?;
                        break;
                    }
                    rest = rest.skip(20);
                }
            }
            (1 | 2, _) => self.o.s(", unknown version"),
            _ if name_of(RIP, command.into()).is_some() => {}
            _ => {
                if self.opt.verbose == 1 {
                    self.dump_under("\n\t", p, p.len);
                }
            }
        }
        if self.opt.verbose > 1 {
            self.dump_under("\n\t", p, p.len);
        }
        Ok(())
    }
    fn rip_family(&mut self, family: u16) {
        self.named(FAMILIES, family, "Unknown (%)");
    }
    fn rip_first(&mut self, p: Part<'_>) -> Done {
        let family = p.u16(0)?;
        // The other fields are zero in this version. Here they stand for a packet of another kind.
        match family {
            0 | 2 if p.u16(2)? != 0 || p.u64(8)? != 0 => {
                p.need(20)?;
                self.dump_under("\n\t  ", p, 20);
            }
            0 | 2 => {
                self.o.s("\n\t  ");
                if family == 0 {
                    self.o.s("AFI 0, ");
                }
                self.ip4(p.array(4)?);
                say!(self, ", metric: {}", p.u32(16)?);
            }
            _ => {
                self.o.s("\n\t AFI ");
                self.rip_family(family);
                self.o.s(", ");
                self.dump_under("\n\t  ", p.skip(4), 16);
                p.need(20)?;
            }
        }
        Ok(())
    }
    /// `false`: nothing is behind it.
    fn rip_second(&mut self, p: Part<'_>, first: bool) -> Done<bool> {
        let family = p.u16(0)?;
        match family {
            0xffff => match p.u16(2)? {
                2 if first => {
                    self.o.s("\n\t  Simple Text Authentication data: ");
                    let word = p.get(4, 16)?;
                self.word(word);
                }
                3 => say!(
                    self,
                    "\n\t  Auth header: Packet Len {}, Key-ID {}, Auth Data Len {}, SeqNo {}, MBZ {}, MBZ {}",
                    p.u16(4)?,
                    p.u8(6)?,
                    p.u8(7)?,
                    p.u32(8)?,
                    p.u32(12)?,
                    p.u32(16)?
                ),
                1 => {
                    self.o.s("\n\t  Auth trailer:");
                    self.dump_under("\n\t  ", p.skip(4), p.len.saturating_sub(4));
                    return Ok(false);
                }
                other => {
                    say!(self, "\n\t  Unknown ({other}) Authentication data:");
                    self.dump_under("\n\t  ", p.skip(4), 16);
                }
            },
            0 | 2 => {
                self.o.s("\n\t  AFI ");
                self.o.s(if family == 0 { "0" } else { "IPv4" });
                self.o.s(", ");
                let mask = p.u32(8)?;
                let start = self.o.0.len();
                self.ip4(p.array(4)?);
                let wide = self.o.0.len() - start;
                let blanks = 15usize.saturating_sub(wide);
                self.o
                    .0
                    .splice(start..start, std::iter::repeat_n(b' ', blanks));
                let bits = mask.leading_ones();
                let bits = match mask.count_ones() == bits {
                    true => bits.to_string(),
                    false => "-1".into(),
                };
                say!(
                    self,
                    "/{bits:<2}, tag 0x{:04x}, metric: {}, next-hop: ",
                    p.u16(2)?,
                    p.u32(16)?
                );
                match p.u32(12)? {
                    0 => self.o.s("self"),
                    _ => self.ip4(p.array(12)?),
                }
            }
            _ => {
                self.o.s("\n\t  AFI ");
                self.rip_family(family);
                self.dump_under("\n\t  ", p.skip(4), 16);
            }
        }
        Ok(true)
    }

    pub(super) fn ripng(&mut self, p: Part<'_>) -> Done {
        self.proto = "ripng";
        if p.len < 4 {
            return Err(Cut);
        }
        let (command, version) = (p.u8(0)?, p.u8(1)?);
        p.need(4)?;
        if version != 1 {
            say!(self, "ripng [version {version}, must be 1]");
            return self.invalid();
        }
        let mut rest = p.skip(4);
        let count = rest.len / 20;
        let left = rest.len % 20;
        match command {
            1 if rest.len == 20 && rest.get(0, 20)? == [&[0; 19][..], &[16]].concat() => {
                self.o.s(" ripng-req dump");
                return Ok(());
            }
            1 => say!(self, " ripng-req {count}"),
            2 => say!(self, " ripng-resp {count}"),
            _ => {
                say!(self, " ripng-{command} ?? {}", p.len);
                return self.invalid();
            }
        }
        if left != 0 {
            say!(self, "[{}]", p.len);
        }
        self.o.c(b':');
        while rest.len >= 20 {
            self.o.s(if self.opt.verbose > 1 { "\n\t" } else { " " });
            self.ip6(rest.array(0)?);
            say!(self, "/{}", rest.u8(18)?);
            let (tag, metric) = (rest.u16(16)?, rest.u8(19)?);
            if tag != 0 {
                say!(self, " [{tag}]");
            }
            if command == 2 {
                say!(self, " ({metric})");
            }
            rest = rest.skip(20);
        }
        if left != 0 {
            return self.invalid();
        }
        Ok(())
    }

    pub(super) fn hsrp(&mut self, p: Part<'_>) -> Done {
        self.proto = "hsrp";
        let version = p.u8(0)?;
        say!(self, "HSRPv{version}");
        if version != 0 {
            return Ok(());
        }
        self.o.c(b'-');
        self.named(HSRP, p.u8(1)?, "unknown (%)");
        say!(self, " {}: state=", p.len);
        self.named(STANDBY, p.u8(2)?, "Unknown (%)");
        say!(self, " group={} ", p.u8(6)?);
        let reserved = p.u8(7)?;
        if reserved != 0 {
            say!(self, "[reserved={reserved}!] ");
        }
        let host = p.array(16)?;
        self.o.s("addr=");
        self.ip4(host);
        if self.opt.verbose > 0 {
            for (name, seconds) in [("hello", p.u8(3)?), ("hold", p.u8(4)?)] {
                say!(self, " {name}time=");
                if seconds >= 60 {
                    say!(self, "{}m", seconds / 60);
                }
                say!(self, "{}s", seconds % 60);
            }
            say!(self, " priority={} auth=\"", p.u8(5)?);
            let word = p.get(8, 8)?;
                self.word(word);
            self.o.c(b'"');
        }
        Ok(())
    }

    /// The Common Address Redundancy Protocol of OpenBSD (carp(4)), which has the number of VRRP.
    fn carp(&mut self, p: Part<'_>, hops: u8) -> Done {
        self.proto = "carp";
        let first = p.u8(0)?;
        let (version, kind) = (first >> 4, first & 15);
        say!(self, "CARPv{version}-");
        self.o.s(if kind == 1 { "advertise" } else { "unknown" });
        say!(self, " {}: ", p.len);
        if hops != 255 {
            say!(self, "[ttl={hops}!] ");
        }
        if version != 2 || kind != 1 {
            return Ok(());
        }
        say!(self, "vhid={} advbase={}", p.u8(1)?, p.u8(5)?);
        say!(self, " advskew={} authlen={} ", p.u8(2)?, p.u8(3)?);
        if self.opt.verbose > 0 && p.d.len() >= p.len && sum(&[p.d]) != 0 {
            say!(self, " (bad carp cksum {:x}!)", p.u16(6)?);
        }
        say!(self, "counter={}", p.u64(8)?);
        Ok(())
    }
    pub(super) fn vrrp(&mut self, p: Part<'_>, h: &Hosts, hops: u8) -> Done {
        if self.opt.kind == Some(Kind::Carp) {
            return self.carp(p, hops);
        }
        self.proto = "vrrp";
        self.o.s("VRRP");
        let first = p.u8(0)?;
        let (version, kind) = (first >> 4, first & 15);
        say!(self, "v{version}, ");
        self.named(&[(1, "Advertisement")], kind, "unknown type (%)");
        say!(self, ", (ttl {hops})");
        if !matches!(version, 2 | 3) || kind != 1 {
            return Ok(());
        }
        let count = usize::from(p.u8(3)?);
        say!(self, ", vrid {}, prio {}", p.u8(1)?, p.u8(2)?);
        let auth = p.u8(4)?;
        if version == 2 {
            self.o.s(", authtype ");
            self.named(&[(0, "none"), (1, "simple"), (2, "ah")], auth, "#%");
            say!(self, ", intvl {}s", p.u8(5)?);
        } else {
            say!(self, ", intvl {}cs", p.u16(4)? & 0xfff);
        }
        say!(self, ", length {}", p.len);
        if self.opt.verbose == 0 {
            return Ok(());
        }
        p.need(8)?;
        if p.d.len() >= p.len {
            // The second version has no addresses in its sum.
            let left = match version {
                2 => sum(&[p.d]),
                _ => h.sum(112, p, p.len),
            };
            if left != 0 {
                say!(self, ", (bad vrrp cksum {:x})", p.u16(6)?);
            }
        }
        self.o.s(", addrs");
        if count > 1 {
            say!(self, "({count})");
        }
        self.o.c(b':');
        let size = if version == 3 && h.is_six() { 16 } else { 4 };
        for i in 0..count {
            let host = p.get(8 + i * size, size)?;
            self.o.c(if i == 0 { b' ' } else { b',' });
            match (host.try_into(), host.try_into()) {
                (Ok(four), _) => self.ip4(four),
                (_, Ok(six)) => self.ip6(six),
                _ => {}
            }
        }
        if version == 2 && auth == 1 {
            let word = p.get(8 + count * 4, 8)?;
            self.o.s(" auth \"");
                self.word(word);
            self.o.c(b'"');
        }
        Ok(())
    }
}
