//! TCP (RFC 9293) and UDP (RFC 768).
use super::{
    appletalk::port_of_socket,
    bfd::BFD,
    ip::{corrected, Address, Hosts},
    *,
};

const FIN: u8 = 1;
const SYN: u8 = 2;
const RST: u8 = 4;
const ACK: u8 = 16;
const URG: u8 = 32;
/// The most connections whose first numbers are remembered.
const TALKS: usize = 1 << 18;

/// How the options of a segment came to their end.
enum Ending {
    Good,
    /// They make no sense from here on, so that nothing else is shown.
    Bad,
}

impl Address {
    fn ip(self) -> IpAddr {
        match self {
            Address::Four(a) => a.into(),
            Address::Six(a) => a.into(),
        }
    }
}

impl Show {
    pub(super) fn tcp(&mut self, p: Part<'_>, h: &Hosts, shown: bool) -> Done {
        self.proto = "tcp";
        if p.need(4).is_err() {
            if !shown {
                self.hosts_alone(h);
            }
            return Err(Cut);
        }
        let (from, to) = (p.u16(0)?, p.u16(2)?);
        if shown {
            self.port(true, from);
            self.o.s(" > ");
            self.port(true, to);
            self.o.s(": ");
        } else {
            self.ports(h, true, from, to);
        }
        p.need(20)?;
        let head = usize::from(p.u8(12)? >> 4) * 4;
        if head < 20 {
            say!(
                self,
                " tcp {} [bad hdr length {head} - too short, < 20]",
                p.len.saturating_sub(head)
            );
            return Ok(());
        }
        let length = p.len.saturating_sub(head);
        if self.opt.quiet {
            self.o.s("tcp ");
            self.o.dec((p.len as u32).wrapping_sub(head as u32));
            if head > p.len {
                say!(self, " [bad hdr length {head} - too long, > {}]", p.len);
            }
            return Ok(());
        }
        let flags = p.u8(13)?;
        self.o.s("Flags [");
        if flags == 0 {
            self.o.s("none");
        }
        for (bit, letter) in b"FSRP.UEW".iter().enumerate() {
            if flags & 1 << bit != 0 {
                self.o.c(*letter);
            }
        }
        self.o.c(b']');
        if head > p.len {
            say!(self, " [bad hdr length {head} - too long, > {}]", p.len);
            return Ok(());
        }
        if self.opt.verbose > 0 && !self.opt.no_sums && !h.fragment && p.d.len() >= p.len {
            let there = p.u16(16)?;
            let left = h.sum(6, p, p.len);
            self.o.s(", cksum 0x");
            self.o.hex4(there);
            if left == 0 {
                self.o.s(" (correct)");
            } else {
                self.o.s(" (incorrect -> 0x");
                self.o.hex4(corrected(there, left));
                self.o.c(b')');
            }
        }

        let (mut seq, mut ack) = (p.u32(4)?, p.u32(8)?);
        // The numbers from which the shown ones count, for each direction.
        let mut base = (0, 0);
        if flags & ACK != 0 && !self.opt.absolute {
            let (a, b) = (h.from.ip(), h.to.ip());
            let first = (from, a) < (to, b);
            let talk = if first {
                Talk(a, from, b, to)
            } else {
                Talk(b, to, a, from)
            };
            let turned = |(x, y): (u32, u32)| if first { (x, y) } else { (y, x) };
            match self.talks.get(&talk) {
                Some(&known) if flags & SYN == 0 => {
                    base = turned(known);
                    seq = seq.wrapping_sub(base.0);
                    ack = ack.wrapping_sub(base.1);
                }
                _ => {
                    // A program that captures for days must not remember all of them.
                    if self.talks.len() >= TALKS {
                        self.talks.clear();
                    }
                    self.talks.insert(talk, turned((seq, ack.wrapping_sub(1))));
                }
            }
        }
        if length > 0 || flags & (SYN | FIN | RST) != 0 || self.opt.verbose > 1 {
            self.o.s(", seq ");
            self.o.dec(seq);
            if length > 0 {
                self.o.c(b':');
                self.o.dec(seq.wrapping_add(length as u32));
            }
        }
        if flags & ACK != 0 {
            self.o.s(", ack ");
            self.o.dec(ack);
        }
        self.o.s(", win ");
        self.o.dec(p.u16(14)?);
        if flags & URG != 0 {
            self.o.s(", urg ");
            self.o.dec(p.u16(18)?);
        }
        if head > 20 {
            self.o.s(", options [");
            match self.tcp_options(p, h, head, flags, base) {
                Ok(Ending::Good) => {}
                Ok(Ending::Bad) => return Ok(()),
                Err(cut) => {
                    let end = self.o.0.trim_ascii_end().len();
                    self.o.0.truncate(end);
                    return Err(cut);
                }
            }
            self.o.c(b']');
        }
        self.o.s(", length ");
        self.o.dec(length as u64);
        if length == 0 {
            return Ok(());
        }
        let data = p.skip(head);
        if flags & RST != 0 && self.opt.verbose > 0 {
            self.o.s(" [RST ");
            self.o.text(data.d);
            if data.d.len() < data.len {
                return Err(Cut);
            }
            self.o.c(b']');
            return Ok(());
        }
        self.tcp_data(from, to, data)
    }

    fn tcp_data(&mut self, from: u16, to: u16, p: Part<'_>) -> Done {
        use app::Text;
        match self.opt.kind {
            None => {}
            Some(Kind::Domain) => return self.dns_over_tcp(p),
            Some(Kind::Resp) => return self.resp(p),
            Some(_) => return Ok(()),
        }
        let has = |port| from == port || to == port;
        if has(22) {
            return self.ssh(p);
        }
        let texts = [
            (21, &Text::FTP),
            (25, &Text::SMTP),
            (43, &Text::WHOIS),
            (80, &Text::HTTP),
            (8080, &Text::HTTP),
            (554, &Text::RTSP),
            (8554, &Text::RTSP),
        ];
        if let Some((_, kind)) = texts.iter().find(|(port, _)| has(*port)) {
            self.o.s(": ");
            return self.lines(kind, p);
        }
        if has(53) {
            return self.dns_over_tcp(p);
        }
        if has(23) {
            return self.telnet(p);
        }
        if has(179) {
            return self.bgp(p);
        }
        if has(646) {
            return self.ldp(p);
        }
        if has(6379) {
            return self.resp(p);
        }
        if has(6653) || has(6633) {
            return self.openflow(p);
        }
        if has(1723) {
            return self.pptp(p);
        }
        if has(639) {
            return self.msdp(p);
        }
        if has(323) {
            return self.rpki(p);
        }
        if has(2049) {
            return self.nfs_over_tcp(p, if to == 2049 { from } else { to });
        }
        Ok(())
    }

    fn tcp_options(
        &mut self,
        p: Part<'_>,
        h: &Hosts,
        head: usize,
        flags: u8,
        base: (u32, u32),
    ) -> Done<Ending> {
        let mut at = 20;
        while at < head {
            if at > 20 {
                self.o.c(b',');
            }
            self.broken = at + 2 > p.d.len();
            let kind = p.u8(at)?;
            if kind < 2 {
                self.o.s(if kind == 0 { "eol" } else { "nop" });
                at += 1;
                if kind == 0 {
                    break;
                }
                continue;
            }
            let size = usize::from(p.u8(at + 1)?);
            self.broken = false;
            let left = head - at;
            if size < 2 || size > left {
                self.o.s("[bad opt]");
                if at > 20 {
                    self.o.c(b']');
                }
                return Ok(Ending::Bad);
            }
            // The fields of an option that has a length of its own are read whatever its
            // length says, as long as the header has them.
            let fixed = match kind {
                2 | 20 | 28 => 4,
                3 => 3,
                4 => 2,
                6 | 7 | 11 | 12 | 13 => 6,
                8 => 10,
                19 => 18,
                _ => size,
            };
            self.o.s(match kind {
                2 => "mss",
                3 => "wscale",
                4 => "sackOK",
                5 => "sack",
                6 => "echo",
                7 => "echoreply",
                8 => "TS",
                11 => "cc",
                12 => "ccnew",
                13 => "ccecho",
                19 => "md5",
                20 => "scps",
                28 => "uto",
                29 => "tcp-ao",
                30 => "mptcp",
                34 => "tfo",
                254 => "exp",
                _ => "unknown-",
            });
            let good = fixed <= left
                && match kind {
                    30 => {
                        let good = size >= 3;
                        if good {
                            self.o.c(b' ');
                            self.o.dec(size as u64);
                            self.o.c(b' ');
                        }
                        good && self.multipath(p.slice(at, size), flags)?
                    }
                    19 => {
                        self.tcp_digest(p.slice(at, fixed).get(2, 16)?, p, h, head);
                        true
                    }
                    254 => size >= 4 && self.experiment(p.slice(at, size))?,
                    _ => {
                        self.option(p.slice(at, fixed), kind, base)?;
                        true
                    }
                };
            if !good {
                self.o.s("[bad opt]");
                return Ok(Ending::Bad);
            }
            if fixed != size {
                self.o.s("[len ");
                self.o.dec(size as u64);
                self.o.c(b']');
            }
            at += fixed;
        }
        Ok(Ending::Good)
    }

    /// The digest of a segment (RFC 2385).
    fn tcp_digest(&mut self, given: &[u8], p: Part<'_>, h: &Hosts, head: usize) {
        let data = p.d.get(head..).filter(|_| p.d.len() == p.len && !h.fragment);
        let why = match (&self.opt.secret, data) {
            (None, _) => "shared secret not supplied with -M",
            (_, None) => "snaplen too short",
            (Some(secret), Some(data)) => {
                // The header is without its options, and its checksum is 0.
                let parts = [&h.pseudo(6, p.len), &p.d[..16], &[0; 2], &p.d[18..20], data, secret];
                let right = bu_mac::digest("md5", &parts) == given;
                return self.o.s(if right { " valid" } else { "  (invalid)" });
            }
        };
        say!(self, " {why}, can't check - ");
        self.o.hexes(given);
    }

    fn option(&mut self, p: Part<'_>, kind: u8, base: (u32, u32)) -> Done {
        match kind {
            2 => {
                self.o.c(b' ');
                self.o.dec(p.u16(2)?);
            }
            3 => {
                self.o.c(b' ');
                self.o.dec(p.u8(2)?);
            }
            4 => {}
            5 if (p.len - 2) % 8 != 0 => self.o.s(" invalid sack"),
            5 => {
                self.o.c(b' ');
                self.o.dec(((p.len - 2) / 8) as u64);
                self.o.c(b' ');
                for at in (2..p.len).step_by(8) {
                    let (start, end) = (p.u32(at)?, p.u32(at + 4)?);
                    self.o.c(b'{');
                    self.o.dec(start.wrapping_sub(base.1));
                    self.o.c(b':');
                    self.o.dec(end.wrapping_sub(base.1));
                    self.o.c(b'}');
                }
            }
            6 | 7 | 11 | 12 | 13 => {
                self.o.c(b' ');
                self.o.dec(p.u32(2)?);
            }
            8 => {
                self.o.s(" val ");
                self.o.dec(p.u32(2)?);
                self.o.s(" ecr ");
                self.o.dec(p.u32(6)?);
            }
            20 => say!(self, " cap {:02x} id {}", p.u8(2)?, p.u8(3)?),
            28 => {
                let value = p.u16(2)?;
                let unit = if value & 1 != 0 { 60 } else { 1 };
                say!(self, " 0x{value:x} {}", u32::from(value >> 1) * unit);
            }
            29 if p.len < 4 => self.o.s(" (invalid)"),
            29 => {
                say!(self, " keyid {} rnextkeyid {}", p.u8(2)?, p.u8(3)?);
                if p.len > 4 {
                    self.o.s(" mac 0x");
                    self.o.hexes(p.get(4, p.len - 4)?);
                }
            }
            34 => {
                self.o.s("  ");
                self.fast_open(p.skip(2))?;
            }
            _ => {
                self.o.dec(kind);
                if p.len > 2 {
                    self.o.s(" 0x");
                    self.o.hexes(p.get(2, p.len - 2)?);
                }
            }
        }
        Ok(())
    }
    /// The cookie of TCP Fast Open (RFC 7413).
    fn fast_open(&mut self, p: Part<'_>) -> Done {
        match p.len {
            0 => self.o.s("cookiereq"),
            4 | 6 | 8 | 10 | 12 | 14 | 16 => {
                self.o.s("cookie ");
                self.o.hexes(p.get(0, p.len)?);
            }
            _ => self.o.s("(invalid)"),
        }
        Ok(())
    }
    /// An option that shares its number with others (RFC 6994).
    fn experiment(&mut self, p: Part<'_>) -> Done<bool> {
        let magic = p.u16(2)?;
        if magic == 0xf989 {
            self.o.s("-tfo ");
            self.fast_open(p.skip(4))?;
        } else {
            say!(self, "-{magic:04x}");
        }
        Ok(true)
    }

    /// Multipath TCP (RFC 8684). `false`: an option of this kind does not have this length.
    fn multipath(&mut self, p: Part<'_>, flags: u8) -> Done<bool> {
        let (kind, low) = (p.u8(2)? >> 4, p.u8(2)? & 15);
        let name = [
            "capable",
            "join",
            "dss",
            "add-addr",
            "rem-addr",
            "prio",
            "fail",
            "fast-close",
        ];
        let Some(name) = name.get(usize::from(kind)) else {
            self.o.s("unknown");
            return Ok(true);
        };
        self.o.s(name);
        let (syn, ack) = (flags & SYN != 0, flags & ACK != 0);
        match (kind, p.len) {
            (0, 4 | 12) if syn => self.capable(p, low)?,
            (0, 20 | 22) if !syn && ack => self.capable(p, low)?,
            (1, 12 | 16) if syn && (p.len == 12 || ack) => {
                if low & 1 != 0 || low > 1 {
                    self.o.s(" backup");
                }
                let id = p.u8(3)?;
                if p.len == 12 {
                    say!(
                        self,
                        " id {id} token 0x{:x} nonce 0x{:x}",
                        p.u32(4)?,
                        p.u32(8)?
                    );
                } else {
                    say!(
                        self,
                        " id {id} hmac 0x{:x} nonce 0x{:x}",
                        p.u64(4)?,
                        p.u32(12)?
                    );
                }
            }
            (1, 24) if ack => {
                self.o.s(" hmac 0x");
                self.o.hexes(p.get(4, 20)?);
            }
            (2, 4..) if !syn => return self.data_sequence(p),
            (3, 8 | 10 | 16 | 18 | 20 | 22 | 28 | 30) => {
                self.o.s(match low {
                    0 => " v1",
                    1 => " v1-echo",
                    _ => " [bad version/echo]",
                });
                say!(self, " id {} ", p.u8(3)?);
                let mut at = if p.len < 20 {
                    self.ip4(p.array(4)?);
                    8
                } else {
                    self.ip6(p.array(4)?);
                    20
                };
                if (p.len - at) % 8 == 2 {
                    say!(self, ":{}", p.u16(at)?);
                    at += 2;
                }
                if p.len > at {
                    say!(self, " hmac 0x{:x}", p.u64(at)?);
                }
            }
            (4, 4..) => {
                self.o.s(" id");
                for id in p.get(3, p.len - 3)? {
                    self.o.c(b' ');
                    self.o.dec(*id);
                }
            }
            (5, 3 | 4) => {
                self.o.s(if low != 0 { " backup" } else { " non-backup" });
                if p.len == 4 {
                    say!(self, " id {}", p.u8(3)?);
                }
            }
            (6, 12) => say!(self, " seq {}", p.u64(4)?),
            (7, 12) => say!(self, " key 0x{:x}", p.u64(4)?),
            _ => return Ok(false),
        }
        Ok(true)
    }
    fn capable(&mut self, p: Part<'_>, version: u8) -> Done {
        if version > 1 {
            say!(self, " Unknown Version ({version})");
            return Ok(());
        }
        say!(self, " v{version}");
        if p.u8(3)? & 0x80 != 0 {
            self.o.s(" csum");
        }
        if p.len >= 12 {
            say!(self, " {{0x{:x}", p.u64(4)?);
            if p.len >= 20 {
                say!(self, ",0x{:x}", p.u64(12)?);
            }
            self.o.c(b'}');
        }
        Ok(())
    }
    fn data_sequence(&mut self, p: Part<'_>) -> Done<bool> {
        let flags = p.u8(3)?;
        if flags & 16 != 0 {
            self.o.s(" fin");
        }
        let mut at = 4;
        for (present, long, name) in [(1, 2, "ack"), (4, 8, "seq")] {
            if flags & present == 0 {
                continue;
            }
            let size = if flags & long != 0 { 8 } else { 4 };
            self.o.c(b' ');
            self.o.s(name);
            self.o.c(b' ');
            if at + size > p.len {
                return Ok(false);
            }
            if size == 8 {
                self.o.dec(p.u64(at)?);
            } else {
                self.o.dec(p.u32(at)?);
            }
            at += size;
        }
        if flags & 4 != 0 {
            if at + 4 > p.len {
                return Ok(false);
            }
            say!(self, " subseq {}", p.u32(at)?);
            if at + 6 > p.len {
                return Ok(false);
            }
            say!(self, " len {}", p.u16(at + 4)?);
            at += 6;
            if at + 2 <= p.len {
                say!(self, " csum 0x{:x}", p.u16(at)?);
                at += 2;
            }
        }
        Ok(at == p.len)
    }

    pub(super) fn udp(&mut self, p: Part<'_>, h: &Hosts, shown: bool) -> Done {
        self.proto = "udp";
        if p.need(4).is_err() {
            if !shown {
                self.hosts(h);
            }
            return Err(Cut);
        }
        let (from, to) = (p.u16(0)?, p.u16(2)?);
        if shown {
            self.port(false, from);
            self.o.s(" > ");
            self.port(false, to);
            self.o.s(": ");
        } else {
            self.ports(h, false, from, to);
        }
        if p.len < 8 {
            say!(self, "truncated-udp {}", p.len);
            return Ok(());
        }
        p.need(6)?;
        let stated = p.size(4)?;
        if stated < 8 {
            say!(self, "truncated-udplength {stated}");
            return Ok(());
        }
        p.need(8)?;
        let data = p.skip(8);
        if let Some(kind) = self.opt.kind {
            if self.udp_kind(kind, data.limit(stated - 8), h)? {
                return Ok(());
            }
        }
        if self.opt.quiet {
            self.o.s("UDP");
            return self.udp_unknown(data, stated - 8);
        }
        if self.opt.kind.is_none() && (from == 2049 || to == 2049) {
            let client = if to == 2049 { from } else { to };
            if self.nfs(data.limit(stated - 8), client)? {
                return Ok(());
            }
        }
        let loud = if h.is_six() { 1 } else { 2 };
        if self.opt.verbose >= loud && !self.opt.no_sums && !h.fragment {
            let there = p.u16(6)?;
            if there == 0 && !h.is_six() {
                self.o.s("[no cksum] ");
            } else if p.d.len() >= p.len.min(stated) {
                // A length that the packet does not have is no part of the sum.
                let left = h.sum(17, p.limit(stated), stated.min(p.len));
                if left == 0 {
                    self.o.s("[udp sum ok] ");
                } else {
                    self.o.s("[bad udp cksum 0x");
                    self.o.hex4(there);
                    self.o.s(" -> 0x");
                    self.o.hex4(corrected(there, left));
                    self.o.s("!] ");
                }
            }
        }
        if self.udp_data(from, to, data.limit(stated - 8), h)? {
            return Ok(());
        }
        self.o.s("UDP");
        self.udp_unknown(data, stated - 8)
    }
    fn udp_unknown(&mut self, data: Part<'_>, stated: usize) -> Done {
        if stated > data.len {
            say!(self, ", bad length {stated} > {}", data.len);
        } else {
            self.o.s(", length ");
            self.o.dec(stated as u64);
        }
        Ok(())
    }

    /// What the user says that datagrams hold. `false`: what this option names is in no datagram.
    fn udp_kind(&mut self, kind: Kind, p: Part<'_>, h: &Hosts) -> Done<bool> {
        match kind {
            Kind::Aodv => self.aodv(p)?,
            Kind::Carp | Kind::Resp => return Ok(false),
            Kind::Domain => self.dns(p, false)?,
            Kind::Netflow => self.netflow(p)?,
            Kind::Pgm => self.pgm(p, h)?,
            Kind::Ptp => self.ptp(p)?,
            Kind::Radius => self.radius(p)?,
            Kind::Rtcp => self.rtcp(p)?,
            Kind::Rtp => self.rtp(p)?,
            Kind::Snmp => self.snmp(p)?,
            Kind::Someip => self.someip(p)?,
            Kind::Tftp => self.tftp(p)?,
            Kind::Vxlan => self.vxlan(p, "VXLAN")?,
        }
        Ok(true)
    }

    /// What the ports say that a datagram holds. `false`: nothing that is decoded.
    fn udp_data(&mut self, from: u16, to: u16, p: Part<'_>, h: &Hosts) -> Done<bool> {
        let has = |port| from == port || to == port;

        if has(53) {
            self.dns(p, false)?;
        } else if has(5353) {
            self.dns(p, true)?;
        } else if has(67) || has(68) {
            self.dhcp(p)?;
        } else if has(69) {
            self.tftp(p)?;
        } else if has(123) {
            self.ntp(p)?;
        } else if has(161) || has(162) {
            self.snmp(p)?;
        } else if has(514) {
            self.syslog(p)?;
        } else if has(520) {
            self.rip(p)?;
        } else if has(521) {
            self.ripng(p)?;
        } else if has(1985) {
            self.hsrp(p)?;
        } else if has(546) || has(547) {
            self.dhcp6(p)?;
        } else if [1645, 1646, 1700, 1812, 1813, 3799].into_iter().any(has) {
            self.radius(p)?;
        } else if has(4789) {
            self.vxlan(p, "VXLAN")?;
        } else if to == 6081 {
            self.geneve(p)?;
        } else if has(1701) {
            self.l2tp(p)?;
        } else if has(646) {
            self.ldp(p)?;
        } else if has(6696) || has(6697) {
            self.babel(p)?;
        } else if (7000..7010).contains(&to) || (7000..7010).contains(&from) {
            self.rx(p, h, from, to)?;
        } else if has(6343) {
            self.sflow(p)?;
        } else if has(4342) {
            self.lisp(p)?;
        } else if has(319) || has(320) {
            self.ptp(p)?;
        } else if (port_of_socket(from) || port_of_socket(to)) && self.kip(p)? {
        } else if has(8472) {
            self.vxlan(p, "OTV")?;
        } else if has(500) {
            self.isakmp(p, h)?;
        } else if has(4500) {
            self.esp_in_udp(p, h)?;
        } else if has(88) || has(750) {
            self.kerberos(p)?;
        } else if has(654) {
            self.aodv(p)?;
        } else if let Some((_, kind)) = BFD.iter().find(|(port, _)| to == *port) {
            self.bfd(p, kind)?;
        } else if to == 3785 {
            self.bfd_echo(p)?;
        } else if has(4790) {
            self.vxlan_gpe(p)?;
        } else if has(6635) {
            self.mpls(p)?;
        } else if has(30490) {
            self.someip(p)?;
        } else if has(5060) {
            self.lines(&app::Text::SIP, p)?;
        } else {
            return Ok(false);
        }
        Ok(true)
    }
}
