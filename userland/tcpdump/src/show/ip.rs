//! The Internet Protocol, both versions, and what is so close to it that it has no ports.
use super::{names::PROTOCOLS, *};

/// Who talks to whom, for the protocols inside: they show it, and their checksums cover it.
#[derive(Clone, Copy)]
pub(super) struct Hosts {
    pub from: Address,
    pub to: Address,
    /// Where the packet ends up, if a routing header says so.
    pub last: Address,
    pub fragment: bool,
}
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Address {
    Four([u8; 4]),
    Six([u8; 16]),
}

impl Hosts {
    pub fn is_six(&self) -> bool {
        matches!(self.from, Address::Six(_))
    }
    /// What stands in front of a segment of TCP where its digest is made (RFC 2385, section 2.0).
    pub fn pseudo(&self, protocol: u8, length: usize) -> Vec<u8> {
        let length = (length as u32).to_be_bytes();
        match (&self.from, &self.last) {
            (Address::Four(from), Address::Four(to)) => {
                [&from[..], to, &[0, protocol], &length[2..]].concat()
            }
            (Address::Six(from), Address::Six(to)) => {
                [&from[..], to, &length, &[0, 0, 0, protocol]].concat()
            }
            _ => Vec::new(),
        }
    }
    /// The checksum of `p` with the addresses in front of it (RFC 768, RFC 8200). It is 0 if
    /// the one in the packet is right.
    pub fn sum(&self, protocol: u8, p: Part<'_>, length: usize) -> u16 {
        let length = (length as u32).to_be_bytes();
        let protocol = [0, 0, 0, protocol];
        let bytes = |a: &Address| match a {
            Address::Four(a) => (*a, 4, [0; 16]),
            Address::Six(a) => ([0; 4], 16, *a),
        };
        let (from, to) = (bytes(&self.from), bytes(&self.last));
        fn slice(a: &([u8; 4], usize, [u8; 16])) -> &[u8] {
            if a.1 == 4 {
                &a.0
            } else {
                &a.2
            }
        }
        sum(&[slice(&from), slice(&to), &length, &protocol, p.d])
    }
}

impl Show {
    fn host(&mut self, a: Address) {
        match a {
            Address::Four(a) => self.ip4(a),
            Address::Six(a) => self.ip6(a),
        }
    }
    pub(super) fn hosts(&mut self, h: &Hosts) {
        self.host(h.from);
        self.o.s(" > ");
        self.host(h.to);
        self.o.s(": ");
    }
    /// The addresses, for a packet that ends before its ports.
    pub(super) fn hosts_alone(&mut self, h: &Hosts) {
        self.hosts(h);
        self.o.0.pop();
    }
    /// The same with ports.
    pub(super) fn ports(&mut self, h: &Hosts, tcp: bool, from: u16, to: u16) {
        self.host(h.from);
        self.o.c(b'.');
        self.port(tcp, from);
        self.o.s(" > ");
        self.host(h.to);
        self.o.c(b'.');
        self.port(tcp, to);
        self.o.s(": ");
    }

    /// Either version, as the first bits say.
    pub(super) fn ip_any(&mut self, p: Part<'_>) -> Done {
        if p.len < 1 {
            self.o.s("truncated-ip 0");
            return Ok(());
        }
        match p.u8(0)? >> 4 {
            4 => self.ipv4(p),
            6 => self.ipv6(p),
            version => {
                say!(self, "unknown ip {version}");
                Ok(())
            }
        }
    }

    pub(super) fn ipv4(&mut self, p: Part<'_>) -> Done {
        self.deeper(|show| show.ipv4_packet(p))
    }
    fn ipv4_packet(&mut self, p: Part<'_>) -> Done {
        self.proto = "ip";
        if !self.opt.ether {
            self.o.s("IP ");
        }
        self.broken = p.d.len() < 4;
        let length = p.len;
        if length < 20 {
            say!(self, " [length {length} < 20]");
            return self.invalid();
        }
        let head: [u8; 20] = p.array(0)?;
        let word = |at: usize| u16::from_be_bytes([head[at], head[at + 1]]);
        if head[0] >> 4 != 4 {
            say!(self, " [version {} != 4]", head[0] >> 4);
            return self.invalid();
        }
        let size = usize::from(head[0] & 15) * 4;
        if size < 20 {
            say!(self, " [header length {size} < 20]");
            return self.invalid();
        }
        let stated = usize::from(word(2));
        let mut total = stated;
        if total > length {
            say!(self, "[total length {total} > length {length}]");
            self.invalid()?;
            self.o.c(b' ');
        }
        if total < size {
            // An interface that cuts segments itself gives packets without a length.
            if total > 0 {
                say!(self, " [total length {total} < {size}]");
                return self.invalid();
            }
            total = length;
        }
        // What was cut off on the way is missed below, and not here.
        let packet = Part {
            d: p.limit(total).d,
            len: total,
        };
        let offset = word(6);
        let protocol = head[9];
        if self.opt.verbose > 0 {
            self.o.s("(tos 0x");
            self.o.hex(head[1]);
            self.o
                .s(["", ",ECT(1)", ",ECT(0)", ",CE"][usize::from(head[1] & 3)]);
            if head[8] >= 1 {
                self.o.s(", ttl ");
                self.o.dec(head[8]);
            }
            self.o.s(", id ");
            self.o.dec(word(4));
            self.o.s(", offset ");
            self.o.dec((offset & 0x1fff) * 8);
            self.o.s(", flags ");
            self.flags(
                offset.into(),
                &[(0x2000, "+"), (0x4000, "DF"), (0x8000, "rsvd")],
            );
            self.o.s(", proto ");
            self.o
                .s(name_of(PROTOCOLS, protocol.into()).unwrap_or("unknown"));
            self.o.s(" (");
            self.o.dec(protocol);
            self.o.s("), length ");
            self.o.dec(total as u64);
            if stated == 0 {
                self.o.s(" [was 0, presumed TSO]");
            }
            if size > 20 {
                self.o.s(", options (");
                self.ipv4_options(packet.slice(20, size - 20))?;
                self.o.c(b')');
            }
            if !self.opt.no_sums && packet.d.len() >= size {
                let left = sum(&[&packet.d[..size]]);
                if left != 0 {
                    say!(
                        self,
                        ", bad cksum {:x} (->{:x})!",
                        word(10),
                        corrected(word(10), left)
                    );
                }
            }
            self.o.s(")\n    ");
        }
        let from = Address::Four([head[12], head[13], head[14], head[15]]);
        let to = Address::Four([head[16], head[17], head[18], head[19]]);
        let mut hosts = Hosts {
            from,
            to,
            last: to,
            fragment: offset & 0x3fff != 0,
        };
        if offset & 0x1fff != 0 {
            self.hosts(&hosts);
            self.protocol(protocol);
            return Ok(());
        }
        if let Some(last) = routed(packet, size) {
            hosts.last = Address::Four(last);
        }
        if !has_ports(protocol) {
            self.hosts(&hosts);
        }
        self.inside(protocol, packet.skip(size), &hosts, false, head[8])
    }

    fn ipv4_options(&mut self, p: Part<'_>) -> Done {
        let mut at = 0;
        while at < p.len {
            if at > 0 {
                self.o.c(b',');
            }
            let kind = p.u8(at)?;
            let size = if kind < 2 {
                1
            } else {
                usize::from(p.u8(at + 1)?)
            };
            let name = match kind {
                0 => "EOL",
                1 => "NOP",
                7 => "RR",
                0x44 => "timestamp",
                0x82 => "security",
                0x83 => "LSRR",
                0x89 => "SSRR",
                0x94 => "RA",
                _ => "",
            };
            if name.is_empty() {
                say!(self, "unknown {kind}");
            } else {
                self.o.s(name);
            }
            if size < 1 || kind > 1 && size < 2 || at + size > p.len {
                say!(self, " [bad length {size}]");
                return Ok(());
            }
            let option = p.slice(at, size);
            option.need(size)?;
            match kind {
                0 => return Ok(()),
                0x44 => self.time_option(option)?,
                7 | 0x83 | 0x89 => self.route_option(option)?,
                0x94 if size == 4 => {
                    let value = option.u16(2)?;
                    if value != 0 {
                        say!(self, " value {value}");
                    }
                }
                _ => {}
            }
            at += size;
        }
        Ok(())
    }
    fn route_option(&mut self, p: Part<'_>) -> Done {
        if p.len < 3 {
            self.o.s(" [bad length ");
            self.o.dec(p.len as u64);
            self.o.c(b']');
            return Ok(());
        }
        if (p.len + 1) & 3 != 0 {
            say!(self, " [bad length {}]", p.len);
        }
        let pointer = p.size(1)? & 0xff;
        let next = pointer.wrapping_sub(1);
        // The first address is at byte 4, and each has four.
        if !(4..128).contains(&pointer) || pointer & 3 != 0 {
            say!(self, " [bad ptr {pointer}]");
        }
        let mut at = 3;
        while at < p.len {
            self.o.c(b' ');
            self.ip4(p.array(at)?);
            if at < next {
                self.o.c(b',');
            }
            at += 4;
        }
        Ok(())
    }
    fn time_option(&mut self, p: Part<'_>) -> Done {
        if p.len < 4 {
            say!(self, "[bad length {}]", p.len);
            return Ok(());
        }
        self.o.s(" TS{");
        let kind = p.u8(3)? & 15;
        let size = if kind == 0 { 4 } else { 8 };
        if (p.len - 4) & (size - 1) != 0 {
            say!(self, "[bad length {}]", p.len);
        }
        let pointer = usize::from(p.u8(2)?);
        let next = pointer.wrapping_sub(1);
        if next < 4 || (next.wrapping_sub(4)) & (size - 1) != 0 || pointer > p.len + 1 {
            say!(self, "[bad ptr {pointer}]");
        }
        match kind {
            0 => self.o.s("TSONLY"),
            1 => self.o.s("TS+ADDR"),
            3 => self.o.s("PRESPEC"),
            _ => {
                say!(self, "[bad ts type {kind}]");
                return self.time_end(p);
            }
        }
        let mut before = " ";
        let mut at = 4;
        while at + size <= p.len {
            if next == at {
                before = " ^ ";
            }
            self.o.s(before);
            before = " ";
            say!(self, "{}@", p.u32(at + size - 4)?);
            if size == 8 {
                self.ip4(p.array(at)?);
            }
            at += size;
        }
        if next == p.len {
            self.o.s(" ^ ");
        }
        self.time_end(p)
    }
    fn time_end(&mut self, p: Part<'_>) -> Done {
        let missed = p.u8(3)? >> 4;
        if missed != 0 {
            say!(self, " [{missed} hops not recorded]}} ");
        } else {
            self.o.c(b'}');
        }
        Ok(())
    }

    pub(super) fn ipv6(&mut self, p: Part<'_>) -> Done {
        self.deeper(|show| show.ipv6_packet(p))
    }
    fn ipv6_packet(&mut self, p: Part<'_>) -> Done {
        self.proto = "ip6";
        if !self.opt.ether {
            self.o.s("IP6 ");
        }
        self.broken = p.d.len() < 8;
        let length = p.len;
        if length < 40 {
            say!(self, " [length {length} < 40]");
            return self.invalid();
        }
        let first = p.u32(0)?;
        if first >> 28 != 6 {
            say!(self, " [version {} != 6]", first >> 28);
            return self.invalid();
        }
        let payload = p.size(4)?;
        let mut total = payload + 40;
        if total > length {
            say!(self, "[header+payload length {total} > length {length}]");
            self.invalid()?;
            self.o.c(b' ');
        }
        let (next, hops) = (p.u8(6)?, p.u8(7)?);
        if self.opt.verbose > 0 {
            self.o.c(b'(');
            let class = first >> 20 & 0xff;
            if class != 0 {
                say!(self, "class 0x{class:02x}, ");
            }
            let flow = first & 0xf_ffff;
            if flow != 0 {
                say!(self, "flowlabel 0x{flow:05x}, ");
            }
            let name = name_of(PROTOCOLS, next.into()).unwrap_or("unknown");
            say!(
                self,
                "hlim {hops}, next-header {name} ({next}) payload length: {payload}) "
            );
        }
        // A jumbogram gives its length in the first header.
        if payload == 0 && next == 0 {
            total = length;
        }
        let (from, to) = (Address::Six(p.array(8)?), Address::Six(p.array(24)?));
        let mut hosts = Hosts {
            from,
            to,
            last: to,
            fragment: false,
        };
        let packet = Part {
            d: p.limit(total).d,
            len: total,
        };
        self.headers(next, packet.skip(40), &mut hosts, payload, hops)
    }

    /// The extension headers of IPv6 (RFC 8200), and what follows them.
    fn headers(
        &mut self,
        first: u8,
        mut p: Part<'_>,
        hosts: &mut Hosts,
        payload: usize,
        hops: u8,
    ) -> Done {
        let mut next = first;
        if !has_ports(next) {
            self.hosts(hosts);
        }
        let mut shown = false;
        loop {
            match next {
                0 => {
                    self.proto = "hbhopt";
                    let size = extension(p)?;
                    self.o.s("HBH ");
                    self.ipv6_options(p.limit(size), Some(payload))?;
                    next = p.u8(0)?;
                    p = p.skip(size);
                }
                60 => {
                    self.proto = "dstopt";
                    let size = extension(p)?;
                    self.o.s("DSTOPT ");
                    self.ipv6_options(p.limit(size), None)?;
                    next = p.u8(0)?;
                    p = p.skip(size);
                }
                43 => {
                    self.proto = "rt6";
                    let Some(size) = self.routing(p, hosts)? else {
                        return Ok(());
                    };
                    next = p.u8(0)?;
                    p = p.skip(size);
                }
                44 => {
                    self.proto = "frag6";
                    self.o.s("frag (");
                    p.need(8)?;
                    let offset = p.u16(2)?;
                    if self.opt.verbose > 0 {
                        say!(self, "0x{:08x}:", p.u32(4)?);
                    }
                    say!(self, "{}|{}) ", offset & !7, p.len.saturating_sub(8));
                    hosts.fragment = true;
                    if offset & !7 != 0 {
                        self.o.0.pop();
                        return Ok(());
                    }
                    next = p.u8(0)?;
                    p = p.skip(8);
                }
                _ => return self.inside(next, p, hosts, shown || !has_ports(first), hops),
            }
            shown = true;
        }
    }
    fn ipv6_options(&mut self, p: Part<'_>, hop_by_hop: Option<usize>) -> Done {
        if self.opt.verbose == 0 {
            return Ok(());
        }
        let mut at = 2;
        while at < p.len {
            let kind = p.u8(at)?;
            if kind == 0 {
                self.o.s("(pad1)");
                at += 1;
                continue;
            }
            let size = usize::from(p.u8(at + 1)?);
            match (kind, size) {
                (1, _) => self.o.s("(padn)"),
                (5, 2) => {
                    let value = p.u16(at + 2)?;
                    say!(self, "(rtalert: 0x{value:04x}) ");
                }
                (0xc2, 4) => {
                    let value = p.u32(at + 2)?;
                    match hop_by_hop {
                        Some(payload) if payload != 0 => {
                            say!(self, "(jumbo: {value} - payload len != 0) ")
                        }
                        _ if value < 65536 => say!(self, "(jumbo: {value} - already seen) "),
                        _ => say!(self, "(jumbo: {value}) "),
                    }
                }
                (0xc9, 16) => {
                    self.o.s("(homeaddr: ");
                    self.ip6(p.array(at + 2)?);
                    self.o.c(b')');
                }
                _ => say!(self, "(opt_type 0x{kind:02x}: len={size})"),
            }
            at += 2 + size;
        }
        self.o.c(b' ');
        Ok(())
    }

    /// The routing header. `None`: what follows it cannot be found.
    fn routing(&mut self, p: Part<'_>, hosts: &mut Hosts) -> Done<Option<usize>> {
        p.need(4)?;
        let size = usize::from(p.u8(1)?);
        let (kind, left) = (p.u8(2)?, p.u8(3)?);
        self.o.s("RT6 (len=");
        self.o.dec(size as u64);
        say!(self, ", type={kind}");
        if kind == 0 {
            self.o.s(" [Deprecated]");
        }
        say!(self, ", segleft={left}");
        match kind {
            0 | 2 => {
                let reserved = p.u32(4)?;
                if self.opt.verbose > 0 || reserved != 0 {
                    say!(self, ", rsv=0x{reserved:x}");
                }
                if size % 2 == 1 {
                    self.invalid()?;
                    return Ok(None);
                }
                for i in 0..size / 2 {
                    say!(self, ", [{i}]");
                    self.ip6(p.array(8 + 16 * i)?);
                }
                if left > 0 && size >= 2 {
                    hosts.last = Address::Six(p.array(8 + 16 * (size / 2 - 1))?);
                }
            }
            4 => {
                let (last, flags, tag) = (usize::from(p.u8(4)?), p.u8(5)?, p.u16(6)?);
                say!(self, ", last-entry={last}");
                if self.opt.verbose > 0 || flags != 0 {
                    say!(self, ", flags=0x{flags:x}");
                }
                say!(self, ", tag={tag}");
                if size % 2 == 1 {
                    self.invalid()?;
                    return Ok(None);
                }
                for i in 0..size / 2 {
                    say!(self, ", [{i}]");
                    self.ip6(p.array(8 + 16 * i)?);
                }
                if left > 0 && size >= 2 {
                    hosts.last = Address::Six(p.array(8)?);
                }
            }
            _ => {
                self.o.s(" (unknown type)");
                self.invalid()?;
                return Ok(None);
            }
        }
        self.o.s(") ");
        Ok(Some((size + 1) * 8))
    }

    /// The protocol in an IP packet. `shown`: the addresses stand there already, although it
    /// has ports.
    pub(super) fn inside(
        &mut self,
        protocol: u8,
        p: Part<'_>,
        h: &Hosts,
        shown: bool,
        hops: u8,
    ) -> Done {
        match protocol {
            1 if h.is_six() => {
                self.o.s("[ICMP requires IPv4]");
                self.invalid()
            }
            1 => self.icmp(p, h),
            2 if h.is_six() => {
                self.o.s("[IGMP requires IPv4]");
                self.invalid()
            }
            2 => self.igmp(p),
            4 => self.nested(p, false),
            41 => self.nested(p, true),
            6 => self.tcp(p, h, shown),
            17 => self.udp(p, h, shown),
            33 => self.dccp(p, h, shown),
            46 => self.rsvp(p),
            47 => self.gre(p),
            50 => self.esp(p, h, hops),
            51 => self.ah(p, h, hops),
            55 => self.mobile(p),
            135 if h.is_six() => self.mobility(p),
            88 => self.eigrp(p),
            89 => self.ospf(p, h.is_six()),
            103 => self.pim(p, h),
            108 => {
                // What is compressed (RFC 3173) is not decompressed.
                self.proto = "ipcomp";
                p.need(4)?;
                say!(self, "IPComp(cpi=0x{:04x})", p.u16(2)?);
                Ok(())
            }
            112 => self.vrrp(p, h, hops),
            113 => self.pgm(p, h),
            132 => self.sctp(p, h, shown),
            58 if h.is_six() => self.icmp6(p, h),
            58 => {
                self.o.s("[ICMPv6 requires IPv6]");
                self.invalid()
            }
            59 => {
                self.o.s("no next header");
                Ok(())
            }
            _ => {
                self.o.c(b' ');
                self.protocol(protocol);
                say!(self, " {}", p.len);
                Ok(())
            }
        }
    }
    fn nested(&mut self, p: Part<'_>, six: bool) -> Done {
        if six {
            self.ipv6(p)
        } else {
            self.ipv4(p)
        }
    }

    /// The Encapsulating Security Payload (RFC 4303). What it carries is secret.

    /// The Authentication Header (RFC 4302), and what it covers.
    fn ah(&mut self, p: Part<'_>, h: &Hosts, hops: u8) -> Done {
        self.proto = "ah";
        p.need(12)?;
        let words = usize::from(p.u8(1)?);
        let size = (words + 2) * 4;
        self.o.s("AH(");
        if self.opt.verbose > 0 {
            say!(self, "length={words}({size}-bytes),");
        }
        let reserved = p.u16(2)?;
        if reserved != 0 {
            say!(self, "rsv=0x{reserved:x},");
        }
        say!(self, "spi=0x{:08x},seq=0x{:x},icv=0x", p.u32(4)?, p.u32(8)?);
        self.o.hexes(p.get(12, size.saturating_sub(12))?);
        self.o.s("): ");
        self.deeper(|show| show.inside(p.u8(0)?, p.skip(size), h, true, hops))
    }

    /// Group membership (RFC 1112, RFC 2236, and RFC 3376).
    fn igmp(&mut self, p: Part<'_>) -> Done {
        self.proto = "igmp";
        if self.opt.quiet {
            self.o.s("igmp");
            return Ok(());
        }
        let kind = p.u8(0)?;
        match kind {
            0x11 => {
                self.o.s("igmp query");
                self.igmp_query(p)?;
            }
            0x12 | 0x16 | 0x17 => {
                self.o.s(match kind {
                    0x12 => "igmp v1 report ",
                    0x16 => "igmp v2 report ",
                    _ => "igmp leave ",
                });
                self.ip4(p.array(4)?);
                if p.len != 8 {
                    say!(self, " [len {}]", p.len);
                }
            }
            0x22 => {
                self.o.s("igmp v3 report");
                self.igmp_report(p)?;
            }
            _ => say!(self, "igmp-{kind}"),
        }
        if self.opt.verbose > 0 && !self.opt.no_sums && p.d.len() >= p.len && sum(&[p.d]) != 0 {
            say!(self, " bad igmp cksum {:x}!", p.u16(2)?);
        }
        Ok(())
    }
    fn igmp_query(&mut self, p: Part<'_>) -> Done {
        let code = p.u8(1)?;
        if p.len >= 12 {
            self.o.s(" v3");
            if code != 100 {
                let tenths = float(code, 4);
                self.o.s(" [max resp time ");
                if tenths < 600 {
                    say!(self, "{:.1}s", f64::from(tenths) * 0.1);
                } else {
                    self.duration(tenths / 10);
                    if tenths % 10 != 0 {
                        say!(self, ".{}s", tenths % 10);
                    }
                }
                self.o.c(b']');
            }

            let group: [u8; 4] = p.array(4)?;
            if group == [0; 4] {
                return Ok(());
            }
            self.o.s(" [gaddr ");
            self.ip4(group);
            let sources = p.size(10)?;
            if sources > 0 {
                if self.opt.verbose <= 1 {
                    say!(self, ", {sources} source(s)");
                } else {
                    self.o.s(" {");
                    for i in 0..sources {
                        self.o.c(b' ');
                        self.ip4(p.array(12 + 4 * i)?);
                    }
                    self.o.s(" }");
                }
            }
            self.o.c(b']');
            return Ok(());
        }
        if code == 0 {
            self.o.s(" v1");
        } else {
            self.o.s(" v2");
            if code != 100 {
                say!(self, " [max resp time {}.{}s]", code / 10, code % 10);
            }
        }
        let group: [u8; 4] = p.array(4)?;
        if group != [0; 4] {
            self.o.s(" [gaddr ");
            self.ip4(group);
            self.o.c(b']');
        }
        if p.len != 8 {
            say!(self, " [len {}]", p.len);
        }
        Ok(())
    }
    fn igmp_report(&mut self, p: Part<'_>) -> Done {
        if p.len < 16 {
            say!(self, " [invalid len {}]", p.len);
            return Ok(());
        }
        let groups = p.size(6)?;
        say!(self, ", {groups} group record(s)");
        if self.opt.verbose == 0 {
            return Ok(());
        }
        let mut at = 8;
        for _ in 0..groups {
            if p.len < at + 8 {
                say!(self, " [invalid number of groups]");
                return Ok(());
            }
            self.o.s(" [gaddr ");
            self.ip4(p.array(at + 4)?);
            let kind = p.u8(at)?;
            self.o.c(b' ');
            self.group_kind(kind, " [v3-report-#%]");
            let sources = p.size(at + 2)?;
            if p.len < at + 8 + 4 * sources {
                say!(self, " [invalid number of sources {sources}]");
                return Ok(());
            }
            if self.opt.verbose == 1 {
                say!(self, ", {sources} source(s)");
            } else {
                self.o.s(" {");
                for i in 0..sources {
                    self.o.c(b' ');
                    self.ip4(p.array(at + 8 + 4 * i)?);
                }
                self.o.s(" }");
            }
            at += 8 + 4 * sources;
            self.o.c(b']');
        }
        Ok(())
    }
    pub(super) fn group_kind(&mut self, kind: u8, unknown: &str) {
        let names = [
            (1, "is_in"),
            (2, "is_ex"),
            (3, "to_in"),
            (4, "to_ex"),
            (5, "allow"),
            (6, "block"),
        ];
        self.named(&names, kind, unknown);
    }
    /// Seconds as `1h2m3s`.
    pub(super) fn duration(&mut self, seconds: u32) {
        let (h, m, s) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
        if h > 0 {
            say!(self, "{h}h{m:02}m{s:02}s");
        } else if m > 0 {
            say!(self, "{m}m{s:02}s");
        } else {
            say!(self, "{s}s");
        }
    }
}

/// These show the addresses together with their ports.
fn has_ports(protocol: u8) -> bool {
    matches!(protocol, 6 | 17 | 33 | 132)
}
/// The length of an extension header that has to be there.
fn extension(p: Part<'_>) -> Done<usize> {
    let size = (usize::from(p.u8(1)?) + 1) * 8;
    p.need(size)?;
    Ok(size)
}
/// The value of an 8-bit field that is a small floating-point number from 128 on (RFC 3376).
pub(super) fn float(value: u8, bits: u8) -> u32 {
    let value = u32::from(value);
    if value < 128 {
        return value;
    }
    let mantissa = value & ((1 << bits) - 1) | 1 << bits;
    mantissa << ((value >> bits & 7) + 3)
}
/// What a checksum should have been, from what is left with the one that is there.
pub(super) fn corrected(there: u16, left: u16) -> u16 {
    let total = u32::from(there) + u32::from(left);
    ((total & 0xffff) + (total >> 16)) as u16
}
/// The last address of a source route that has not ended.
fn routed(p: Part<'_>, size: usize) -> Option<[u8; 4]> {
    let options = p.slice(20, size - 20);
    let mut at = 0;
    while at < options.d.len() {
        let kind = options.u8(at).ok()?;
        let length = match kind {
            0 => return None,
            1 => 1,
            _ => usize::from(options.u8(at + 1).ok()?),
        };
        if length < 1 || kind > 1 && length < 2 || at + length > options.len {
            return None;
        }
        if matches!(kind, 0x83 | 0x89) && length >= 7 {
            let pointer = usize::from(options.u8(at + 2).ok()?);
            return if pointer > length {
                None
            } else {
                options.array(at + length - 4).ok()
            };
        }
        at += length;
    }
    None
}
